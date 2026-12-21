{-# LANGUAGE OverloadedStrings #-}
{-# LANGUAGE LambdaCase #-}

-- | Compiler-issued finalization byte owners and their dependency seals.
-- Receipts name bounded materialized views without duplicating bodies inline.
module Tidepool.FinalizedModuleArtifacts
  ( FinalizedModuleArtifacts, captureFinalizedModuleArtifacts, captureWithCompletedFinalizations
  , FinalizedModuleCapture, detachFinalizedModuleCapture
  , FinalizedArtifactFailure(..), FinalizedPayloadKind(..)
  , FinalizedPayloadUsage, emptyFinalizedPayloadUsage, chargeFinalizedPayload
  , captureFinalizedModuleTypeInterfaces, finalizedTypeInterfaces
  , materializeFinalizedModuleArtifacts, materializeFinalizedModuleArtifactsWithOutputs
  , emptyFinalizedModuleArtifacts, encodeFinalizedModuleArtifacts, finalizedInterfaceSeals, finalizedValueInterfaceSeals
  , LocalFinalizedAdmission, finalizedLocalAdmissions
  , localFinalizedInterface, localFinalizedHomeUnits, localFinalizedSourceSha256
  , localFinalizedRequirements, localFinalizedCore, localFinalizedInterfaceBody, localFinalizedPackageBody, localFinalizedPackageEvidence, localFinalizedCoreBody, revalidateLocalFinalizedAdmission
  , revalidateLocalFinalizedAdmissionWith
  , matchesCapturedFinalization ) where

import Codec.CBOR.Decoding qualified as D
import Codec.CBOR.Read (deserialiseFromBytes)
import Codec.CBOR.Encoding
import Control.DeepSeq (force)
import Control.Exception (Exception, IOException, bracket, evaluate, throwIO, try)
import Control.Monad (forM, forM_, unless, when)
import Data.ByteString qualified as BS
import Data.ByteString.Lazy qualified as BL
import Data.IORef (IORef, newIORef, readIORef, writeIORef)
import Data.List (sortOn)
import Data.Map.Strict qualified as Map
import Data.Set qualified as Set
import Data.Text qualified as T
import GHC.Driver.Env (HscEnv, hsc_all_home_unit_ids)
import GHC.Unit.Home.ModInfo (HomeModInfo(..))
import GHC.Unit.Module (Module, ModuleName, moduleName, moduleUnit, moduleNameString, mkModule, mkModuleName)
import GHC.Unit.Module.ModIface (mi_module)
import GHC.Unit.Types (unitIdString, unitString, stringToUnit)
import System.Directory (makeAbsolute, createDirectoryIfMissing, removeFile)
import System.FilePath ((</>), normalise, isAbsolute)
import System.IO.Error (isAlreadyExistsError)
import System.IO (openBinaryTempFile, hClose, hIsClosed)
import System.Posix.Files (createLink, getSymbolicLinkStatus, isRegularFile)
import System.Mem.StableName (StableName, makeStableName)

import Tidepool.ArtifactBytes
import Tidepool.DependencyEvidence (DependencyEvidence(..), DependencyModule(..), DependencySource(..))
import Tidepool.BoundedRead (FileObservations, withFileObservations, readFileAtMost)
import Tidepool.ExactHydration
  ( OriginalInterfaceArtifacts, ExactIfaceArtifact(..), originalInterfaceBody, originalInterfaceSha256, originalRetainedInterface, originalSessionInterfaces, originalProducedSessionInterfaces )
import Tidepool.FinalizedModule (FinalizedModule, finalizedHomeModInfo, homeInterfaceUsageOwners)
import Tidepool.FinalizedCore (captureFinalizedCore, isUnsupportedFinalizedCore)
import Tidepool.PackageWitness (PackageImportEvidence(..), PackageImportRoot(..), encodePackageImports, decodeCapturedPackageImports)
import Tidepool.Timing (readTimingEnabled, emitCount)
import Tidepool.Session (capturedSessionInterface, capturedSessionInterfaceEvidence, capturedSessionInterfaceBody, capturedSessionInterfaceEvidenceBodies)

-- Producer retention budgets. The Rust receiver enforces its own descriptor
-- and operation budgets. Selected TYPE bodies also consume compiler retention.
interfaceLimit, packageLimit, coreLimit, payloadLimit :: Int
interfaceLimit = 32 * 1024 * 1024
packageLimit = 4 * 1024 * 1024
coreLimit = 32 * 1024 * 1024
payloadLimit = 128 * 1024 * 1024

data FinalizedArtifactFailure
  = MissingFinalizedSource String String
  | MissingFinalizedInterface String String
  | MissingFinalizedPackages String String
  | MissingFinalizedDependency String String
  | DuplicateFinalizedOwner String String
  | FinalizedOwnerKeyMismatch String String
  | InvalidFinalizedHomeOwner String String
  | DuplicateFinalizedSource String String
  | DuplicateFinalizedSourcePath FilePath
  | InvalidFinalizedSource FilePath
  | InvalidFinalizedPackage String String
  | InvalidFinalizedPayloadSize { finalizedPayloadKind :: FinalizedPayloadKind
      , observedPayloadBytes :: Int, maximumPayloadBytes :: Int }
  | FinalizedPayloadBudgetExceeded { finalizedPayloadKind :: FinalizedPayloadKind
      , observedPayloadBytes :: Int, maximumPayloadBytes :: Int }
  | CapturedFinalizedPayloadChanged FilePath
  deriving Show
instance Exception FinalizedArtifactFailure

data FinalizedPayloadKind
  = OriginalInterfacePayload | OriginalPackagePayload | OriginalCorePayload
  | ValueInterfacePayload | ValuePackagePayload | TypeInterfacePayload
  deriving (Eq, Show)

newtype FinalizedPayloadUsage = FinalizedPayloadUsage Int
  deriving (Eq, Show)

emptyFinalizedPayloadUsage :: FinalizedPayloadUsage
emptyFinalizedPayloadUsage = FinalizedPayloadUsage 0

chargeFinalizedPayload :: FinalizedPayloadUsage -> FinalizedPayloadKind -> Int
  -> Either FinalizedArtifactFailure FinalizedPayloadUsage
chargeFinalizedPayload (FinalizedPayloadUsage used) kind bytes
  | bytes <= 0 || bytes > limit = Left (InvalidFinalizedPayloadSize kind bytes limit)
  | total > payloadLimit = Left (FinalizedPayloadBudgetExceeded kind total payloadLimit)
  | otherwise = Right (FinalizedPayloadUsage total)
  where
    total = used + bytes
    limit = case kind of
      OriginalInterfacePayload -> interfaceLimit
      OriginalPackagePayload -> packageLimit
      OriginalCorePayload -> coreLimit
      ValueInterfacePayload -> interfaceLimit
      ValuePackagePayload -> packageLimit
      TypeInterfacePayload -> interfaceLimit

-- A capture is sequential and attempt-local. Refusing one addition leaves any
-- previously returned owner usable and stops before retaining subsequent bodies.
chargePayload :: IORef FinalizedPayloadUsage -> FinalizedPayloadKind -> Int -> IO ()
chargePayload budget kind bytes = do
  used <- readIORef budget
  next <- either throwIO pure (chargeFinalizedPayload used kind bytes)
  writeIORef budget next

-- This identity pairs in-memory consumers with the exact compiler object that
-- issued their files and the exact package facts used to encode its sidecar.
-- A stable name retains neither that object nor its Core.
data FinalizationIdentity = FinalizationIdentity !(StableName FinalizedModule) !PackageImportEvidence
  deriving (Eq)

instance Show FinalizationIdentity where
  show _ = "FinalizationIdentity"

data CapturedModule = CapturedModule
  !T.Text !T.Text !T.Text !ArtifactBytes !ArtifactBytes !(Maybe ArtifactBytes)
  ![(T.Text,T.Text,T.Text)] !FinalizationIdentity
  deriving (Eq, Show)

data CapturedModules = CapturedModules FilePath [CapturedModule]

data CapturedValueInterface = CapturedValueInterface
  T.Text T.Text ArtifactBytes ArtifactBytes [(T.Text,T.Text,T.Text)]

data CapturedTypeInterface = CapturedTypeInterface
  ExactIfaceArtifact ArtifactBytes [(T.Text,T.Text,T.Text)]

-- Selected type interfaces never enter the original source/native inventory.
data FinalizedModuleArtifacts = FinalizedModuleArtifacts
  [T.Text] (Maybe CapturedModules) [CapturedValueInterface] [CapturedTypeInterface] !FinalizedPayloadUsage

-- Only this owner can project an admission from a completed capture. There is
-- no decoder or public constructor: serialized descriptors cannot mint it.
data LocalFinalizedAdmission = LocalFinalizedAdmission [T.Text] FilePath CapturedModule
  deriving (Eq, Show)

-- Completed source versions can share these bytes across stages. Keep the
-- home census and ordered requirements but detach the output directory.
data FinalizedModuleCapture = FinalizedModuleCapture ![T.Text] !CapturedModule

detachFinalizedModuleCapture :: LocalFinalizedAdmission -> FinalizedModuleCapture
detachFinalizedModuleCapture (LocalFinalizedAdmission units _ row) =
  FinalizedModuleCapture (force units) row

-- Owner-free targets still carry the complete compiler home-unit census.
emptyFinalizedModuleArtifacts :: HscEnv -> FinalizedModuleArtifacts
emptyFinalizedModuleArtifacts env = FinalizedModuleArtifacts
  (map (T.pack . unitIdString) (Set.toAscList (hsc_all_home_unit_ids env))) Nothing [] [] emptyFinalizedPayloadUsage

-- Held capture owns bodies and logical output paths; only materialization
-- writes packet files and issues output checks.
captureFinalizedModuleArtifacts
  :: OriginalInterfaceArtifacts -> HscEnv -> Map.Map ModuleName FinalizedModule
  -> Map.Map ModuleName PackageImportEvidence -> DependencyEvidence -> FilePath
  -> IO FinalizedModuleArtifacts
captureFinalizedModuleArtifacts = captureWithCompletedFinalizations Map.empty

captureWithCompletedFinalizations
  :: Map.Map Module FinalizedModuleCapture
  -> OriginalInterfaceArtifacts -> HscEnv -> Map.Map ModuleName FinalizedModule
  -> Map.Map ModuleName PackageImportEvidence -> DependencyEvidence -> FilePath
  -> IO FinalizedModuleArtifacts
captureWithCompletedFinalizations completed originals env finalized packages evidence directory = do
  absoluteDirectory <- normalise <$> makeAbsolute directory
  timing <- readTimingEnabled
  budget <- newIORef emptyFinalizedPayloadUsage
  let homeUnits = map (T.pack . unitIdString) (Set.toAscList (hsc_all_home_unit_ids env))
      owners = map originalKey (Map.elems finalized)
  forM_ (duplicates owners) $ \(unit,name) -> throwIO (DuplicateFinalizedOwner unit name)
  forM_ (Map.toAscList finalized) $ \(key,original) -> do
    let (unit,name) = originalKey original
    unless (moduleNameString key == name) $ throwIO (FinalizedOwnerKeyMismatch unit name)
    unless (T.pack unit `elem` homeUnits) $ throwIO (InvalidFinalizedHomeOwner unit name)
  let ordinaryNodes = filter (not . dependencyModuleBoot) (dependencyModules evidence)
  forM_ (duplicates [(dependencyModuleUnit node,dependencyModuleName node) | node <- ordinaryNodes]) $
    \(unit,name) -> throwIO (DuplicateFinalizedSource unit name)
  sourceModules <- forM (filter (not . null . dependencyModuleSource) ordinaryNodes) $ \node -> do
    path <- sourcePath (dependencyModuleSource node)
    pure ((dependencyModuleUnit node,dependencyModuleName node),path)
  sources <- forM (dependencySources evidence) $ \source -> do
    path <- sourcePath (dependencySourcePath source)
    unless (validDigest (dependencySourceSha256 source)) $ throwIO (InvalidFinalizedSource path)
    pure (path,dependencySourceSha256 source)
  forM_ (duplicates (map snd sourceModules) ++ duplicates (map fst sources)) $
    throwIO . DuplicateFinalizedSourcePath
  let sourceOwners = Map.fromList sourceModules
      sourceHashes = Map.fromList sources
      consumedSource unit name = Map.lookup (unit,name) sourceOwners >>= (`Map.lookup` sourceHashes)
      selectedPackages = Map.fromListWith Set.union
        [((packageUnit root,packageModule root),Set.singleton root)
        | original <- Map.elems finalized
        , Just roots <- [Map.lookup (moduleName (mi_module (hm_iface (finalizedHomeModInfo original)))) packages]
        , root <- packageInterfaces roots]
  forM_ (Map.keys (Map.filter ((> 1) . Set.size) selectedPackages)) $
    \(unit,name) -> throwIO (InvalidFinalizedPackage unit name)
  issuedRows <- forM (sortOn originalKey (Map.elems finalized)) $ \original -> do
    identity <- evaluate original >>= makeStableName
    let iface = hm_iface (finalizedHomeModInfo original)
        owner = mi_module iface
        unit = unitString (moduleUnit owner)
        name = moduleNameString (moduleName owner)
    source <- T.pack <$> maybe (throwIO (MissingFinalizedSource unit name)) pure (consumedSource unit name)
    interfaceBody <- originalInterfaceBody originals owner
      >>= maybe (throwIO (MissingFinalizedInterface unit name)) pure
    roots <- maybe (throwIO (MissingFinalizedPackages unit name)) pure (Map.lookup (moduleName owner) packages)
    let interfaceSHA = T.pack (artifactSha256 interfaceBody)
    chargePayload budget OriginalInterfacePayload (artifactLength interfaceBody)
    requirements <- forM (homeInterfaceUsageOwners env iface) $ \(requiredUnit,requiredName) -> do
      unless (T.pack requiredUnit `elem` homeUnits) $
        throwIO (MissingFinalizedDependency requiredUnit requiredName)
      let requiredOwner = mkModule (stringToUnit requiredUnit)
            (mkModuleName requiredName)
      sha <- originalInterfaceSha256 originals requiredOwner
        >>= maybe (throwIO (MissingFinalizedDependency requiredUnit requiredName)) pure
      unless (validDigest sha) $ throwIO (MissingFinalizedDependency requiredUnit requiredName)
      pure (T.pack requiredUnit,T.pack requiredName,T.pack sha)
    let issued = FinalizationIdentity identity roots
    case Map.lookup owner completed of
      Just (FinalizedModuleCapture units row@(CapturedModule u n sha body sidecar core dependencies previous))
        | previous == issued && units == homeUnits && u == T.pack unit && n == T.pack name
        , sha == source && body == interfaceBody && dependencies == requirements -> do
          chargePayload budget OriginalPackagePayload (artifactLength sidecar)
          forM_ core (chargePayload budget OriginalCorePayload . artifactLength)
          emitCount timing "finalized_module_capture_reuses" 1
          pure row
      _ -> do
        -- A matched row already checked this ordered package inventory
        -- against the same HOME census. Mixed-row conflicts are checked above.
        forM_ (duplicates [(packageUnit root,packageModule root) | root <- packageInterfaces roots]) $
          \(requiredUnit,requiredName) -> throwIO (InvalidFinalizedPackage requiredUnit requiredName)
        forM_ (packageInterfaces roots) $ \root ->
          when (T.pack (packageUnit root) `elem` homeUnits
              || null (packageUnit root) || null (packageModule root)
              || not (isAbsolute (packagePath root)) || not (validDigest (packageSha256 root))) $
            throwIO (InvalidFinalizedPackage (packageUnit root) (packageModule root))
        emitCount timing "finalized_package_encoding_attempts" 1
        sidecar <- evaluate (encodePackageImports (ExactIfaceArtifact unit name "" (T.unpack interfaceSHA) []) roots)
        chargePayload budget OriginalPackagePayload (BS.length sidecar)
        let package = captureArtifactBytes sidecar
        emitCount timing "finalized_package_encoding_completions" 1
        emitCount timing "finalized_package_encoded_bytes" (fromIntegral (artifactLength package))
        core <- captureFinalizedCore original >>= \case
          Right bytes -> chargePayload budget OriginalCorePayload (artifactLength bytes) >> pure (Just bytes)
          Left refusal | isUnsupportedFinalizedCore refusal -> pure Nothing
                       | otherwise -> throwIO refusal
        pure (CapturedModule (T.pack unit) (T.pack name) source interfaceBody package core
          (force requirements) (FinalizationIdentity identity (force roots)))
  let rows = issuedRows
  let required = Set.fromList [(unit,name)
        | CapturedModule _ _ _ _ _ _ dependencies _ <- rows, (unit,name,_) <- dependencies]
  issuedValues <- forM [snapshot | snapshot <- originalSessionInterfaces originals ++ originalProducedSessionInterfaces originals
      , let (owner,_) = capturedSessionInterface snapshot
      , (T.pack (unitString (moduleUnit owner)),T.pack (moduleNameString (moduleName owner))) `Set.member` required
          || maybe False (const True) (capturedSessionInterfaceEvidence snapshot)] $ \snapshot -> do
    let (owner,body) = capturedSessionInterfaceBody snapshot
        unit = unitString (moduleUnit owner)
        name = moduleNameString (moduleName owner)
        artifact = ExactIfaceArtifact unit name "" (artifactSha256 body) []
    (packageBody,requirementBody,nominalOwners) <- maybe
      (throwIO (MissingFinalizedPackages unit name)) pure (capturedSessionInterfaceEvidenceBodies snapshot)
    let packageBytes = artifactBytes packageBody
        requirementBytes = artifactBytes requirementBody
    _ <- either fail pure (decodeCapturedPackageImports artifact packageBytes)
    let owners = Set.fromList nominalOwners
    case deserialiseFromBytes (checkValueRequirements owners) (BL.fromStrict requirementBytes) of
      Right (remaining,()) | BL.null remaining -> pure ()
      _ -> fail "captured value requirements differ from its decoded binding types"
    dependencies <- forM (Set.toAscList owners) $ \(requiredUnit,requiredName) -> do
      unless (T.pack requiredUnit `elem` homeUnits && (requiredUnit,requiredName) /= (unit,name))
        (throwIO (MissingFinalizedDependency requiredUnit requiredName))
      sha <- originalInterfaceSha256 originals (mkModule (stringToUnit requiredUnit) (mkModuleName requiredName))
        >>= maybe (throwIO (MissingFinalizedDependency requiredUnit requiredName)) pure
      pure (T.pack requiredUnit,T.pack requiredName,T.pack sha)
    chargePayload budget ValueInterfacePayload (artifactLength body)
    chargePayload budget ValuePackagePayload (artifactLength packageBody)
    pure (CapturedValueInterface (T.pack unit) (T.pack name) body packageBody dependencies)
  let values = issuedValues
  forM_ (duplicates [(unit,name) | CapturedValueInterface unit name _ _ _ <- values]) $
    \(unit,name) -> throwIO (DuplicateFinalizedOwner (T.unpack unit) (T.unpack name))
  usage <- readIORef budget
  pure (FinalizedModuleArtifacts homeUnits (Just (CapturedModules absoluteDirectory rows)) values [] usage)
  where
    originalKey original = let owner = mi_module (hm_iface (finalizedHomeModInfo original))
      in (unitString (moduleUnit owner),moduleNameString (moduleName owner))
    sourcePath path = do
      when (null path) $ throwIO (InvalidFinalizedSource path)
      normalise <$> makeAbsolute path

-- Nonfresh compiler interfaces remain available to type witnesses without
-- issuing source hashes, defining Core, local original admissions or output
-- files. Their existing selected input owner retains transport authority.
captureFinalizedModuleTypeInterfaces
  :: OriginalInterfaceArtifacts -> HscEnv -> Map.Map ModuleName FinalizedModule
  -> FinalizedModuleArtifacts -> IO FinalizedModuleArtifacts
captureFinalizedModuleTypeInterfaces originals env selected artifacts@(FinalizedModuleArtifacts units captured values previous used) = do
  budget <- newIORef used
  let originalOwners = Map.keysSet (finalizedLocalAdmissions artifacts)
  rows <- forM (Map.toAscList selected) $ \(key,original) -> do
    let iface = hm_iface (finalizedHomeModInfo original)
        owner = mi_module iface
        unit = unitString (moduleUnit owner)
        name = moduleNameString (moduleName owner)
    unless (moduleNameString key == name) (throwIO (FinalizedOwnerKeyMismatch unit name))
    unless (T.pack unit `elem` units) (throwIO (InvalidFinalizedHomeOwner unit name))
    when ((unit,name) `Set.member` originalOwners) (throwIO (DuplicateFinalizedOwner unit name))
    (artifact,body) <- maybe (throwIO (MissingFinalizedInterface unit name)) pure
      (originalRetainedInterface originals owner)
    actual <- originalInterfaceBody originals owner
      >>= maybe (throwIO (MissingFinalizedInterface unit name)) pure
    unless (actual == body && (exactUnit artifact,exactModule artifact) == (unit,name)
        && exactSha256 artifact == artifactSha256 body
        && exactRequirements artifact == homeInterfaceUsageOwners env iface)
      (throwIO (MissingFinalizedInterface unit name))
    chargePayload budget TypeInterfacePayload (artifactLength body)
    requirements <- forM (homeInterfaceUsageOwners env iface) $ \(requiredUnit,requiredName) -> do
      unless (T.pack requiredUnit `elem` units) (throwIO (MissingFinalizedDependency requiredUnit requiredName))
      sha <- originalInterfaceSha256 originals (mkModule (stringToUnit requiredUnit) (mkModuleName requiredName))
        >>= maybe (throwIO (MissingFinalizedDependency requiredUnit requiredName)) pure
      pure (T.pack requiredUnit,T.pack requiredName,T.pack sha)
    pure (CapturedTypeInterface artifact body requirements)
  let allTypes = previous ++ rows
  forM_ (duplicates [(exactUnit artifact,exactModule artifact) | CapturedTypeInterface artifact _ _ <- allTypes]) $ \(unit,name) ->
    throwIO (DuplicateFinalizedOwner unit name)
  -- Selected TYPE bodies remain in this owner's retention budget. They carry
  -- no original or value descriptors in the packet.
  usage <- readIORef budget
  pure (FinalizedModuleArtifacts units captured values allTypes usage)

-- Ordinary archives are self-contained. World stages may instead reference
-- exact payloads pinned by the receiver. Both use the same captured bytes,
-- logical budget and destination-relative names.
materializeFinalizedModuleArtifacts :: FilePath -> FinalizedModuleArtifacts -> IO FinalizedModuleArtifacts
materializeFinalizedModuleArtifacts directory artifacts =
  fst <$> materializeFinalizedModuleArtifactsWithOutputs mempty directory artifacts

materializeFinalizedModuleArtifactsWithOutputs :: FileOffer -> FilePath -> FinalizedModuleArtifacts
  -> IO (FinalizedModuleArtifacts,[(FilePath,DeliveredArtifact)])
materializeFinalizedModuleArtifactsWithOutputs offered directory artifacts@(FinalizedModuleArtifacts units captured values types usage) =
  case captured of
    Nothing -> pure (artifacts,[])
    Just (CapturedModules _ rows) -> do
      destination <- normalise <$> makeAbsolute directory
      createDirectoryIfMissing True destination
      let payloads = concat
            [[("hi",interfaceLimit,interface),("packages.cbor",packageLimit,package)]
              ++ maybe [] (\payload -> [("core",coreLimit,payload)]) core
            | CapturedModule _ _ _ interface package core _ _ <- rows]
            ++ concat [[("value.hi",interfaceLimit,interface),("value.packages.cbor",packageLimit,package)]
              | CapturedValueInterface _ _ interface package _ <- values]
      timing <- readTimingEnabled
      outputs <- forM payloads $ \(suffix,limit,body) -> do
        let output = payloadPath destination suffix body
            bytes = artifactBytes body
            count = artifactLength body
        when (count <= 0 || count > limit) $
          throwIO (CapturedFinalizedPayloadChanged output)
        delivery <- deliverArtifact offered body $ do
          linked <- bracket (openBinaryTempFile destination "finalized-payload.tmp")
            (\(temporary,handle) -> do
              closed <- hIsClosed handle
              unless closed (hClose handle)
              removeFile temporary)
            (\(temporary,handle) -> do
              BS.hPut handle bytes
              hClose handle
              emitCount timing "finalized_payload_materializations" 1
              emitCount timing "finalized_payload_materialized_bytes" (fromIntegral count)
              try (createLink temporary output) :: IO (Either IOException ()))
          case linked of
            Left failure | not (isAlreadyExistsError failure) -> throwIO failure
            _ -> pure ()
          outputStatus <- getSymbolicLinkStatus output
          unless (isRegularFile outputStatus) $
            throwIO (CapturedFinalizedPayloadChanged output)
          -- A successful link installs the exact file just closed. Only a
          -- collision introduces unknown bytes. Publication independently
          -- verifies all output seals after the complete packet is staged.
          case linked of
            Right () -> pure ()
            Left _ -> do
              owned <- readFileAtMost output (count + 1)
              emitCount timing "finalized_payload_validation_bytes" (fromIntegral (BS.length owned))
              unless (owned == bytes) $
                throwIO (CapturedFinalizedPayloadChanged output)
        pure (output,delivery)
      pure (FinalizedModuleArtifacts units (Just (CapturedModules destination rows)) values types usage,outputs)

payloadPath :: FilePath -> String -> ArtifactBytes -> FilePath
payloadPath directory suffix body = directory </> (artifactSha256 body ++ ".finalized." ++ suffix)
finalizedInterfaceSeals :: FinalizedModuleArtifacts -> [((T.Text,T.Text),T.Text)]
finalizedInterfaceSeals artifacts =
  finalizedValueInterfaceSeals artifacts ++ [((T.pack unit,T.pack name),T.pack (exactSha256 artifact))
    | ((unit,name),(artifact,_)) <- Map.toAscList (finalizedTypeInterfaces artifacts)]

finalizedValueInterfaceSeals :: FinalizedModuleArtifacts -> [((T.Text,T.Text),T.Text)]
finalizedValueInterfaceSeals (FinalizedModuleArtifacts _ _ values _ _) =
  [((unit,name),T.pack (artifactSha256 body)) | CapturedValueInterface unit name body _ _ <- values]

-- The hydrated value types determine the exact number and identities of the
-- requirements. The writer may enumerate those owners in any order.
checkValueRequirements :: Set.Set (String,String) -> D.Decoder s ()
checkValueRequirements expected = do
  count <- D.decodeListLen
  unless (count == Set.size expected) (fail "captured value requirement count")
  consume expected
  where
    consume remaining
      | Set.null remaining = pure ()
      | otherwise = do
          width <- D.decodeListLen
          unless (width == 2) (fail "captured value requirement shape")
          owner <- (,) <$> (T.unpack <$> D.decodeString) <*> (T.unpack <$> D.decodeString)
          unless (Set.member owner remaining) (fail "captured value requirement owner")
          consume (Set.delete owner remaining)

finalizedLocalAdmissions :: FinalizedModuleArtifacts -> Map.Map (String,String) LocalFinalizedAdmission
finalizedLocalAdmissions (FinalizedModuleArtifacts units captured _ _ _) = case captured of
  Nothing -> Map.empty
  Just (CapturedModules directory rows) -> Map.fromList
    [((T.unpack unit,T.unpack name),LocalFinalizedAdmission units directory row)
    | row@(CapturedModule unit name _ _ _ _ _ _) <- rows]

finalizedTypeInterfaces :: FinalizedModuleArtifacts -> Map.Map (String,String) (ExactIfaceArtifact,ArtifactBytes)
finalizedTypeInterfaces artifacts@(FinalizedModuleArtifacts _ _ _ types _) = Map.union
  (Map.map (\proof -> let (artifact,_,_) = localFinalizedInterface proof
    in (artifact,localFinalizedInterfaceBody proof)) (finalizedLocalAdmissions artifacts))
  (Map.fromList [((exactUnit artifact,exactModule artifact),(artifact,body))
    | CapturedTypeInterface artifact body _ <- types])

localFinalizedInterface :: LocalFinalizedAdmission -> (ExactIfaceArtifact,FilePath,String)
localFinalizedInterface admission@(LocalFinalizedAdmission _ directory
    (CapturedModule unit name _ interface package _ _ _)) =
  ( ExactIfaceArtifact (T.unpack unit) (T.unpack name) (payloadPath directory "hi" interface)
      (payloadSha interface) (Map.keys (localFinalizedRequirements admission))
  , payloadPath directory "packages.cbor" package, payloadSha package )

localFinalizedHomeUnits :: LocalFinalizedAdmission -> Set.Set String
localFinalizedHomeUnits (LocalFinalizedAdmission units _ _) = Set.fromList (map T.unpack units)

localFinalizedSourceSha256 :: LocalFinalizedAdmission -> String
localFinalizedSourceSha256 (LocalFinalizedAdmission _ _ (CapturedModule _ _ source _ _ _ _ _)) = T.unpack source

localFinalizedRequirements :: LocalFinalizedAdmission -> Map.Map (String,String) String
localFinalizedRequirements (LocalFinalizedAdmission _ _ (CapturedModule _ _ _ _ _ _ requirements _)) =
  Map.fromList [((T.unpack unit,T.unpack name),T.unpack sha) | (unit,name,sha) <- requirements]

localFinalizedCore :: LocalFinalizedAdmission -> Maybe (FilePath,String)
localFinalizedCore (LocalFinalizedAdmission _ directory (CapturedModule _ _ _ _ _ core _ _)) =
  (\payload -> (payloadPath directory "core" payload,payloadSha payload)) <$> core

matchesCapturedFinalization :: LocalFinalizedAdmission -> FinalizedModule -> PackageImportEvidence -> IO Bool
matchesCapturedFinalization (LocalFinalizedAdmission _ _
    (CapturedModule _ _ _ _ _ _ _ (FinalizationIdentity captured packages))) original currentPackages = do
  current <- evaluate original >>= makeStableName
  pure (captured == current && packages == currentPackages)

-- Admission already owns these immutable bodies. Paths are receipt/provenance
-- views; publishing a new file still requires its independent output checks.
revalidateLocalFinalizedAdmission :: LocalFinalizedAdmission -> IO (Either String ())
revalidateLocalFinalizedAdmission admission =
  withFileObservations (\observations -> revalidateLocalFinalizedAdmissionWith observations admission)

revalidateLocalFinalizedAdmissionWith :: FileObservations -> LocalFinalizedAdmission -> IO (Either String ())
revalidateLocalFinalizedAdmissionWith _ (LocalFinalizedAdmission _ _
    (CapturedModule _ _ _ interface package core _ _)) =
  pure (() <$ mapM validate ((interfaceLimit,interface):(packageLimit,package)
    : maybe [] (\body -> [(coreLimit,body)]) core))
  where
    validate (limit,body)
      | artifactLength body <= 0 || artifactLength body > limit = Left "invalid captured finalized payload length"
      | otherwise = Right ()

localFinalizedInterfaceBody :: LocalFinalizedAdmission -> ArtifactBytes
localFinalizedInterfaceBody (LocalFinalizedAdmission _ _ (CapturedModule _ _ _ body _ _ _ _)) = body

localFinalizedPackageBody :: LocalFinalizedAdmission -> ArtifactBytes
localFinalizedPackageBody (LocalFinalizedAdmission _ _ (CapturedModule _ _ _ _ body _ _ _)) = body

localFinalizedPackageEvidence :: LocalFinalizedAdmission -> PackageImportEvidence
localFinalizedPackageEvidence (LocalFinalizedAdmission _ _
    (CapturedModule _ _ _ _ _ _ _ (FinalizationIdentity _ packages))) = packages

localFinalizedCoreBody :: LocalFinalizedAdmission -> Maybe ArtifactBytes
localFinalizedCoreBody (LocalFinalizedAdmission _ _ (CapturedModule _ _ _ _ _ body _ _)) = body

capturedRows :: FinalizedModuleArtifacts -> [CapturedModule]
capturedRows (FinalizedModuleArtifacts _ captured _ _ _) = case captured of
  Nothing -> []
  Just (CapturedModules _ rows) -> rows

payloadSha :: ArtifactBytes -> String
payloadSha = artifactSha256

encodeFinalizedModuleArtifacts :: FinalizedModuleArtifacts -> Encoding
encodeFinalizedModuleArtifacts artifacts@(FinalizedModuleArtifacts units _ values _ _) =
  array [encodeString "tidepool-ghc-finalized-module-v2",list encodeString units
    ,list encodeModule (capturedRows artifacts),list encodeValue (sortOn valueOwner values)]
  where
    encodeModule (CapturedModule unit name source interface package core requirements _) =
      array ([encodeString unit,encodeString name,encodeString source]
        ++ payloadFields "hi" interface ++ payloadFields "packages.cbor" package
        ++ [maybe encodeNull (array . payloadFields "core") core,list encodeRequirement requirements])
    valueOwner (CapturedValueInterface unit name _ _ _) = (unit,name)
    encodeValue (CapturedValueInterface unit name interface package requirements) =
      array ([encodeString unit,encodeString name] ++ payloadFields "value.hi" interface ++ payloadFields "value.packages.cbor" package
        ++ [list encodeRequirement requirements])
    encodeRequirement (unit,name,sha) = array (map encodeString [unit,name,sha])
    payloadFields suffix body =
      [encodeString (T.pack (artifactSha256 body ++ ".finalized." ++ suffix))
      ,encodeString (T.pack (artifactSha256 body)),encodeWord64 (fromIntegral (artifactLength body))]

validDigest :: String -> Bool
validDigest value = length value == 64 && all (`elem` (['0'..'9'] ++ ['a'..'f'])) value

duplicates :: Ord a => [a] -> [a]
duplicates = Map.keys . Map.filter (> (1 :: Int)) . Map.fromListWith (+) . map (\value -> (value,1))

array :: [Encoding] -> Encoding
array values = encodeListLen (fromIntegral (length values)) <> foldMap id values
list :: (a -> Encoding) -> [a] -> Encoding
list encode values = encodeListLen (fromIntegral (length values)) <> foldMap encode values
