-- | Private semantic owner and native codecs for one exact finalized pair.
-- Only the codecs below can complete its deferred encoded representations.
module Tidepool.FinalizedModule.Internal
  ( FinalizedModule, newFinalizedModule, finalizedHomeModInfo, finalizedTidyGuts
  , emptyForeignStubs, FinalizedCoreFailure(..), UnsupportedCoreMetadata(..), isUnsupportedFinalizedCore
  , captureFinalizedCore, captureFinalizedInterface, decodeFinalizedCore, attachFinalizedCore
  , finalizedCoreSiteInstances, serializeOriginalInterface, finalizedInterfaceNameCache, sameFinalizedInterfaceOwner, FinalizedIdentity, finalizedIdentity
  , CompletedModuleInterface, retainCompletedModuleInterface, completedModuleInterfaceFinalized
  , completedModuleInterfaceHome, sameCompletedModuleInterfaceOwner
  ) where

import Control.Exception (Exception, displayException, bracket, evaluate, throwIO)
import Control.Monad (unless)
import Control.Concurrent.MVar (MVar, newMVar, modifyMVar)
import Data.ByteString qualified as BS
import Data.IORef (newIORef)
import Data.Maybe (isJust)
import Data.Set qualified as Set
import Data.Word (Word8)
import Data.Unique (Unique, newUnique)
import GHC.Core (bindersOfBinds)
import GHC.Core.InstEnv (ClsInst, instEnvElts)
import GHC.Core.TyCon (TyCon, tyConName)
import GHC.CoreToIface (toIfaceTopBind)
import GHC.Driver.Env (HscEnv(..))
import GHC.Driver.Session (targetProfile)
import GHC.Platform.Profile (Profile)
import GHC.Driver.Env.KnotVars (knotVarsFromModuleEnv)
import GHC.Fingerprint.Type (Fingerprint)
import GHC.Iface.Binary
  ( CompressionIFace(..), TraceBinIFace(..), getWithUserData, putWithUserData, writeBinIface )
import GHC.Iface.Syntax (IfaceBindingX, IfaceMaybeRhs, IfaceTopBndrInfo)
import GHC.IfaceToCore (typecheckWholeCoreBindings)
import GHC.Settings.Config (cProjectVersion)
import GHC.Tc.Utils.Monad (initIfaceCheck)
import GHC.Types.ForeignStubs (ForeignStubs(..), CHeader(..), CStub(..))
import GHC.Driver.Ppr (showSDoc)
import GHC.Types.Name (Name, isExternalName, nameOccName)
import GHC.Types.Name.Occurrence (occNameString)
import GHC.Types.TyThing (TyThing(..))
import GHC.Types.TypeEnv (lookupTypeEnv)
import GHC.Types.Var (varName)
import GHC.Unit.Home.ModInfo (HomeModInfo(..))
import GHC.Unit.Module.Env (mkModuleEnv)
import GHC.Unit.Module.Location (ModLocation)
import GHC.Unit.Module.ModDetails (md_types, md_insts)
import GHC.Unit.Module.ModGuts (CgGuts(..))
import GHC.Unit.Module.ModIface (ModIface, mi_module, mi_iface_hash, mi_final_exts, mi_hsc_src, set_mi_extra_decls)
import GHC.Unit.Module.WholeCoreBindings (WholeCoreBindings(..), emptyIfaceForeign)
import GHC.Unit.Types (Module, UnitId)
import GHC.Utils.Binary
  ( Binary(..), openBinMem, unsafeUnpackBinBuffer, withBinBuffer )
import GHC.Utils.Outputable (text, pprCode)
import Tidepool.NameCacheIdentity (NameCacheIdentity, nameCacheIdentity, captureNameCacheIdentity)
import Tidepool.ArtifactBytes (ArtifactBytes, artifactBytes, artifactLength, captureArtifactBytes)
import Tidepool.ExtractUtil (trySynchronous)
import Tidepool.Timing (readTimingEnabled, emitCount)
import System.Directory (getTemporaryDirectory, removeFile)
import System.IO (openBinaryTempFile, hClose, hIsClosed)
import System.Mem.StableName (StableName, makeStableName)

-- The pair and its encoding profile are issued together. Neither captures a
-- mutable compiler environment; completed representations share this owner.
data FinalizedModule = FinalizedModule
  { ownedHomeModInfo :: HomeModInfo
  , ownedInterfaceIdentity :: !Unique
  , ownedInterfaceNameCache :: !NameCacheIdentity
  , ownedTidyGuts :: CgGuts
  , ownedEncodingProfile :: !Profile
  , ownedForeignStubsEmpty :: !Bool
  , ownedCoreCapture :: MVar (Maybe CoreCapture)
  , ownedInterfaceCapture :: MVar (Maybe ArtifactBytes)
  }

data CoreCapture = EncodedCore !ArtifactBytes | UnsupportedCore !UnsupportedCoreMetadata

finalizedHomeModInfo :: FinalizedModule -> HomeModInfo
finalizedHomeModInfo = ownedHomeModInfo

finalizedInterfaceNameCache :: FinalizedModule -> NameCacheIdentity
finalizedInterfaceNameCache = ownedInterfaceNameCache

-- A fresh source can be prepared before its canonical certificate exists.
-- This key names exactly that live finalization within this compiler.
newtype FinalizedIdentity = FinalizedIdentity Unique deriving (Eq, Ord)

finalizedIdentity :: FinalizedModule -> FinalizedIdentity
finalizedIdentity = FinalizedIdentity . ownedInterfaceIdentity

sameFinalizedInterfaceOwner :: FinalizedModule -> FinalizedModule -> Bool
sameFinalizedInterfaceOwner left right = finalizedIdentity left == finalizedIdentity right

-- The compile loop retains the actual loaded HMI after GHC has tied SOURCE
-- knots. Its immutable interface bytes still belong to the original producer.
-- Only the private loop/codec boundary issues this association; the facade
-- exposes read access, never a raw-HPT constructor.
data CompletedModuleInterface = CompletedModuleInterface FinalizedModule HomeModInfo (StableName HomeModInfo)

retainCompletedModuleInterface :: HscEnv -> FinalizedModule -> HomeModInfo -> IO CompletedModuleInterface
retainCompletedModuleInterface environment original current = do
  unless (ownedInterfaceNameCache original == nameCacheIdentity (hsc_NC environment))
    (throwIO FinalizedCoreCompilerMismatch)
  let produced = hm_iface (ownedHomeModInfo original)
      actual = hm_iface current
  unless (mi_module produced == mi_module actual && mi_hsc_src produced == mi_hsc_src actual
      && mi_iface_hash (mi_final_exts produced) == mi_iface_hash (mi_final_exts actual))
    (throwIO FinalizedCoreInterfaceMismatch)
  home <- evaluate current
  CompletedModuleInterface original home <$> makeStableName home

completedModuleInterfaceFinalized :: CompletedModuleInterface -> FinalizedModule
completedModuleInterfaceFinalized (CompletedModuleInterface original _ _) = original

completedModuleInterfaceHome :: CompletedModuleInterface -> HomeModInfo
completedModuleInterfaceHome (CompletedModuleInterface _ home _) = home

sameCompletedModuleInterfaceOwner :: CompletedModuleInterface -> CompletedModuleInterface -> Bool
sameCompletedModuleInterfaceOwner (CompletedModuleInterface left _ first) (CompletedModuleInterface right _ second) =
  sameFinalizedInterfaceOwner left right && first == second

finalizedTidyGuts :: FinalizedModule -> CgGuts
finalizedTidyGuts = ownedTidyGuts

-- Creating the semantic owner does not encode either representation.
newFinalizedModule :: HscEnv -> HomeModInfo -> CgGuts -> IO FinalizedModule
newFinalizedModule env home guts = do
  profile <- evaluate (targetProfile (hsc_dflags env))
  foreignEmpty <- evaluate (emptyForeignStubs env (cg_foreign guts))
  identity <- newUnique
  issuer <- captureNameCacheIdentity (hsc_NC env)
  FinalizedModule home identity issuer guts profile foreignEmpty
    <$> newMVar Nothing <*> newMVar Nothing

emptyForeignStubs :: HscEnv -> ForeignStubs -> Bool
emptyForeignStubs _ NoStubs = True
emptyForeignStubs env (ForeignStubs (CHeader header) (CStub body initializers finalizers)) =
  null (showSDoc (hsc_dflags env) (pprCode header))
    && null (showSDoc (hsc_dflags env) (pprCode body))
    && null initializers && null finalizers

-- | These facts cannot be reconstructed from Core or a skinny interface.
-- Version 1 refuses them explicitly instead of emitting an incomplete input.
data UnsupportedCoreMetadata
  = ForeignExportStubs
  | ForeignSourceFiles
  | StaticPointerEntries
  | CostCentres
  | ModuleBreakpoints
  deriving (Eq, Show)

data FinalizedCoreFailure
  = FinalizedCoreUnsupported UnsupportedCoreMetadata
  | FinalizedCoreOwnerMismatch
  | FinalizedCoreInterfaceMismatch
  | FinalizedCoreCompilerMismatch
  | FinalizedCoreFormatMismatch
  | FinalizedCoreInterfaceBindingMissing String
  | FinalizedCoreTyConMissing String
  | FinalizedCoreTooLarge
  | FinalizedCoreEncodeFailure String
  | FinalizedCoreDecodeFailure String
  deriving (Eq, Show)

instance Exception FinalizedCoreFailure

isUnsupportedFinalizedCore :: FinalizedCoreFailure -> Bool
isUnsupportedFinalizedCore FinalizedCoreUnsupported{} = True
isUnsupportedFinalizedCore _ = False

-- | A native binary payload, using GHC's Name, FastString and IfaceType
-- tables. Types and coercions never pass through pretty printing or parsing.
-- The metadata tag certifies that every refused CgGuts field was empty at
-- capture, so decoding does not silently default discarded semantic facts.
data FinalizedCore = FinalizedCore
  { coreMagic :: String
  , coreVersion :: Word8
  , coreCompiler :: String
  , coreEmptyMetadata :: Word8
  , coreOwner :: Module
  , coreInterfaceHash :: Fingerprint
  , coreBindings :: [IfaceBindingX IfaceMaybeRhs IfaceTopBndrInfo]
  , coreTyCons :: [Name]
  , corePackages :: [UnitId]
  }

instance Binary FinalizedCore where
  put_ handle core = do
    put_ handle (coreMagic core)
    put_ handle (coreVersion core)
    put_ handle (coreCompiler core)
    put_ handle (coreOwner core)
    put_ handle (coreInterfaceHash core)
    -- No foreign stubs/files, static-pointer entries, cost centres or breaks.
    put_ handle (coreEmptyMetadata core)
    put_ handle (coreBindings core)
    put_ handle (coreTyCons core)
    put_ handle (corePackages core)
  get handle = do
    magic <- get handle
    version <- get handle
    compiler <- get handle
    owner <- get handle
    interfaceHash <- get handle
    metadata <- get handle
    FinalizedCore magic version compiler metadata owner interfaceHash
      <$> get handle <*> get handle <*> get handle

finalizedCoreLimit :: Int
finalizedCoreLimit = 32 * 1024 * 1024

-- Only a complete encoding or a semantic unsupported result fills the slot.
-- modifyMVar restores deferred state on exceptions, including cancellation.
captureFinalizedCore :: FinalizedModule -> IO (Either FinalizedCoreFailure ArtifactBytes)
captureFinalizedCore finalized = modifyMVar (ownedCoreCapture finalized) $ \known -> do
  timing <- readTimingEnabled
  case known of
    Just captured -> do
      emitCount timing "finalized_core_capture_reuses" 1
      pure (known, result captured)
    Nothing -> do
      outcome <- encodeFinalizedCore finalized
      let completed = case outcome of
            Right bytes -> Just (EncodedCore bytes)
            Left (FinalizedCoreUnsupported reason) -> Just (UnsupportedCore reason)
            Left _ -> Nothing
      pure (completed, outcome)
 where
  result (EncodedCore bytes) = Right bytes
  result (UnsupportedCore reason) = Left (FinalizedCoreUnsupported reason)

encodeFinalizedCore :: FinalizedModule -> IO (Either FinalizedCoreFailure ArtifactBytes)
encodeFinalizedCore finalized = case validateFinalized finalized of
  Left failure -> pure (Left failure)
  Right () -> do
    timing <- readTimingEnabled
    emitCount timing "finalized_core_encoding_attempts" 1
    encoded <- trySynchronous $ do
      handle <- openBinMem 4096
      putWithUserData QuietBinIFace NormalCompression handle payload
      withBinBuffer handle (pure . BS.copy)
    case encoded of
      Left failure -> pure (Left (FinalizedCoreEncodeFailure (displayException failure)))
      Right bytes
        | BS.length bytes > finalizedCoreLimit -> pure (Left FinalizedCoreTooLarge)
        | otherwise -> do
            body <- evaluate (captureArtifactBytes bytes)
            emitCount timing "finalized_core_encoding_completions" 1
            emitCount timing "finalized_core_encoded_bytes" (fromIntegral (BS.length bytes))
            pure (Right body)
  where
    guts = finalizedTidyGuts finalized
    interface = hm_iface (finalizedHomeModInfo finalized)
    payload = FinalizedCore
      { coreMagic = "TPFINALCORE"
      , coreVersion = 1
      , coreCompiler = cProjectVersion
      , coreEmptyMetadata = 0
      , coreOwner = cg_module guts
      , coreInterfaceHash = mi_iface_hash (mi_final_exts interface)
      , coreBindings = map toIfaceTopBind (cg_binds guts)
      , coreTyCons = map tyConName (cg_tycons guts)
      , corePackages = Set.toAscList (cg_dep_pkgs guts)
      }

validateFinalized :: FinalizedModule -> Either FinalizedCoreFailure ()
validateFinalized finalized
  | mi_module (hm_iface home) /= cg_module guts = Left FinalizedCoreOwnerMismatch
  | not (ownedForeignStubsEmpty finalized) = unsupported ForeignExportStubs
  | not (null (cg_foreign_files guts)) = unsupported ForeignSourceFiles
  | not (null (cg_spt_entries guts)) = unsupported StaticPointerEntries
  | not (null (cg_ccs guts)) = unsupported CostCentres
  | isJust (cg_modBreaks guts) = unsupported ModuleBreakpoints
  | missing : _ <- missingGlobals = Left (FinalizedCoreInterfaceBindingMissing (label missing))
  | otherwise = () <$ traverse (resolveTyCon home . tyConName) (cg_tycons guts)
  where
    home = finalizedHomeModInfo finalized
    guts = finalizedTidyGuts finalized
    unsupported = Left . FinalizedCoreUnsupported
    missingGlobals =
      [ name | binder <- bindersOfBinds (cg_binds guts)
      , let name = varName binder
      , isExternalName name
      , case lookupTypeEnv (md_types (hm_details home)) name of
          Just AnId{} -> False
          _ -> True ]

-- | Decode against the already admitted and hydrated skinny interface. The
-- caller owns its dependency HPT and the source-free module location. GHC's
-- whole-Core decoder ties local identities into the original declaration
-- environment; it performs neither source compilation nor Template Haskell.
decodeFinalizedCore :: HscEnv -> HomeModInfo -> ModLocation -> ArtifactBytes
  -> IO (Either FinalizedCoreFailure FinalizedModule)
decodeFinalizedCore env home location bytes = do
  admitted <- readFinalizedCore env home (artifactBytes bytes)
  case admitted of
    Left failure -> pure (Left failure)
    Right (core, tycons) -> do
      reconstructed <- trySynchronous $ do
        types <- newIORef (md_types (hm_details home))
        let knotted = env { hsc_type_env_vars = knotVarsFromModuleEnv
              (mkModuleEnv [(coreOwner core, types)]) }
            whole = WholeCoreBindings (coreBindings core) (coreOwner core)
              location emptyIfaceForeign
        bindings <- initIfaceCheck (text "tidepool finalized Core") knotted
          (typecheckWholeCoreBindings types whole)
        newFinalizedModule env home CgGuts
          { cg_module = coreOwner core
          , cg_tycons = tycons
          , cg_binds = bindings
          , cg_ccs = []
          , cg_foreign = NoStubs
          , cg_foreign_files = []
          , cg_dep_pkgs = Set.fromList (corePackages core)
          , cg_modBreaks = Nothing
          , cg_spt_entries = []
          }
      case reconstructed of
        Left failure -> pure (Left (FinalizedCoreDecodeFailure (displayException failure)))
        Right finalized -> case validateFinalized finalized of
          Left failure -> pure (Left failure)
          Right () -> do
            -- Retaining admitted bytes bypasses encoding, not the semantic
            -- checks that ordinary first capture applies to the exact pair.
            modifyMVar (ownedCoreCapture finalized) $ \_ ->
              pure (Just (EncodedCore bytes), ())
            timing <- readTimingEnabled
            emitCount timing "finalized_core_admitted_seeds" 1
            pure (Right finalized)

-- The demanding owner must verify the companion's certified SHA before this
-- operation. Interface fingerprints deliberately exclude defining Core.
-- GHC make can hydrate these native bindings under its dependency HPT without
-- another frontend or an intermediate Core decode/re-encode.
attachFinalizedCore :: HscEnv -> HomeModInfo -> BS.ByteString
  -> IO (Either FinalizedCoreFailure ModIface)
attachFinalizedCore env home bytes = fmap
  (fmap (\(core, _) -> set_mi_extra_decls (Just (coreBindings core)) (hm_iface home)))
  (readFinalizedCore env home bytes)

readFinalizedCore :: HscEnv -> HomeModInfo -> BS.ByteString
  -> IO (Either FinalizedCoreFailure (FinalizedCore, [TyCon]))
readFinalizedCore env home bytes
  | BS.length bytes > finalizedCoreLimit = pure (Left FinalizedCoreTooLarge)
  | otherwise = do
      decoded <- trySynchronous $ do
        handle <- unsafeUnpackBinBuffer bytes
        core <- getWithUserData (hsc_NC env) handle
        pure $ if coreMagic core /= "TPFINALCORE" || coreVersion core /= 1
            || coreEmptyMetadata core /= 0
          then Left FinalizedCoreFormatMismatch
          else if coreCompiler core /= cProjectVersion
            then Left FinalizedCoreCompilerMismatch
          else if coreOwner core /= mi_module (hm_iface home)
            then Left FinalizedCoreOwnerMismatch
          else if coreInterfaceHash core /= mi_iface_hash (mi_final_exts (hm_iface home))
            then Left FinalizedCoreInterfaceMismatch
          else (core,) <$> traverse (resolveTyCon home) (coreTyCons core)
      pure $ case decoded of
        Left failure -> Left (FinalizedCoreDecodeFailure (displayException failure))
        Right result -> result

resolveTyCon :: HomeModInfo -> Name -> Either FinalizedCoreFailure TyCon
resolveTyCon home name = case lookupTypeEnv (md_types (hm_details home)) name of
  Just (ATyCon tycon) -> Right tycon
  _ -> Left (FinalizedCoreTyConMissing (label name))

label :: Name -> String
label = occNameString . nameOccName

-- | Local site evidence comes from the same admitted original interface,
-- including its native class-instance identities, rather than an empty list.
finalizedCoreSiteInstances :: FinalizedModule -> [ClsInst]
finalizedCoreSiteInstances = instEnvElts . md_insts . hm_details . finalizedHomeModInfo

-- The profile was fixed when this original pair was issued. Interface scratch
-- is independent of any receiving packet's destination.
captureFinalizedInterface :: FinalizedModule -> IO ArtifactBytes
captureFinalizedInterface finalized = modifyMVar (ownedInterfaceCapture finalized) $ \known -> do
  timing <- readTimingEnabled
  case known of
    Just body -> do
      emitCount timing "finalized_interface_capture_reuses" 1
      pure (known, body)
    Nothing -> do
      scratch <- getTemporaryDirectory
      emitCount timing "finalized_interface_encoding_attempts" 1
      bytes <- serializeInterfaceWithProfile (ownedEncodingProfile finalized) scratch
        (hm_iface (finalizedHomeModInfo finalized))
      body <- evaluate (captureArtifactBytes bytes)
      emitCount timing "finalized_interface_encoding_completions" 1
      emitCount timing "finalized_interface_encoded_bytes" (fromIntegral (artifactLength body))
      pure (Just body, body)

-- Standalone interface observations do not complete any finalization owner.
serializeOriginalInterface :: HscEnv -> FilePath -> ModIface -> IO BS.ByteString
serializeOriginalInterface env = serializeInterfaceWithProfile (targetProfile (hsc_dflags env))

serializeInterfaceWithProfile :: Profile -> FilePath -> ModIface -> IO BS.ByteString
serializeInterfaceWithProfile profile directory interface =
  bracket (openBinaryTempFile directory "module-product.hi")
    (\(path, handle) -> do
      closed <- hIsClosed handle
      if closed then pure () else hClose handle
      removeFile path)
    (\(path, handle) -> do
      hClose handle
      writeBinIface profile QuietBinIFace NormalCompression path interface
      BS.readFile path)
