{-# LANGUAGE ScopedTypeVariables #-}
{-# LANGUAGE PatternSynonyms #-}

-- | Session type metadata for values retained by the resident JIT.
--
-- A
-- value binding produced by one turn (e.g. @x <- compute@) has a GHC-inferred
-- type we must carry to later turns so references typecheck — WITHOUT GHC ever
-- holding the value (the value lives in the persistent JIT machine's heap,
-- resolved at codegen via the @ExternalEnv@ override keyed on the binder's
-- @stableVarId@; see Resolve.isSessionValVar + emit/expr.rs).
--
-- Thin interface transport:
--
--   * 'mkThinSessionIface' — synthesize a THIN 'ModIface' for a session module
--     @Tidepool.Session.Val.G<g>@ carrying the binder's type 'IfaceDecl' and fixity.
--     NO @mi_extra_decls@ (we never set @Opt_WriteIfSimplifiedCore@ here) and NO
--     @ifIdUnfolding@ — so the front-end typechecker sees the type but GHC has
--     no body to inline. Built directly from @(OccName, Type)@ pairs,
--     NOT by rendering the type back to source (avoids the ppr round-trip that
--     would make pretty-printed syntax part of the type transport contract).
--
--   * 'writeSessionIface' — 'writeBinIface' it to the session @.hi@.
--
--   * 'issueSessionIfaceWithBindings' installs the issuing compiler's thin
--     interface directly and captures the ordinary GHC bytes for later readers.
--
--   * 'injectSessionIface' — per turn, in the fresh batch @runGhc@ extract:
--     'readIface' by RAW path (NOT 'findAndReadIface' — the finder is
--     source-anchored and rejects a source-less module), 'typecheckIface' in
--     'initIfaceCheck' to reconstruct the 'TyThing's, then inject as a NORMAL
--     HPT home module through 'addHomeModInfoToHpt'. The compiler's lexical
--     installation owner separately gives actual imports cycle-owned files.
--     The captured type owner itself grants no Finder location.
--
-- GATING: nothing here runs on the normal one-shot eval path. 'SessionScope'
-- without values or an explicit exact declaration scope is inert; 'GhcPipeline.runPipelineSelected' calls the
-- session machinery only when a scope is supplied.
--
-- 'typecheckIface' reconstructs an
-- iface's @mi_insts@ into @md_insts@ (verified), so a session module that
-- carries instances makes them available to importing reference modules via the
-- HPT. For ordinary value bindings whose types mention only
-- library classes/types — NO replay is needed: the reference module imports
-- @base@ and resolves @Ord Int@/@Num Int@/… at the use site (spike-extract R4).
-- Replaying a USER/orphan instance whose dfun is DEFINED in the injected module
-- requires the self-reference knot ('if_rec_types') that GHC's real
-- 'GHC.Iface.Load.loadInterface' ties; manual injection of such a module is
-- unsupported and fails when the dfun thunk is forced.
module Tidepool.Session
  ( -- * Session identities
    Generation(..)
  , SessionModuleKind(..)
  , SessionModule(..)
  , renderSessionModule
  , sessionModuleString
  , parseSessionModule
  , isReservedSessionModuleName
  , isSessionValModule
  , sessionHiPath
    -- * Injected session scope
  , SessionScope(..)
  , emptySessionScope
  , isSessionScopeActive
    -- * Thin interface transport
  , mkThinSessionIface
  , mkThinSessionIfaceWithFixities
  , writeSessionIface
  , injectSessionIface
  , issueSessionIfaceWithBindings, injectSessionIfaceWithBindings, captureHydratedSessionInterface
  , injectSessionScope
  , CapturedSessionInterface, capturedSessionInterface, capturedSessionInterfaceEvidence, capturedSessionInterfaceBody, capturedSessionInterfaceEvidenceBodies, capturedSessionCompilerProduct, sameCapturedSessionInterfaceOwner
  , injectSessionScopeWithCaptures
    -- * Persistent binder identity
  , sessionBinderName
    -- * Reserved scaffold binders
  , scaffoldTargetName
  , preparedScaffoldTargetName
  , preparedResumeTargetName
  , preparedApplyEntryTargetName
  , preparedApplyValueTargetName
  , scaffoldOutputBase
  , evalUserBinder
  ) where

import Tidepool.ArtifactBytes
import Tidepool.Timing (readTimingEnabled, emitCount)
import Tidepool.BoundedRead (readFileAtMost)
import GHC.Driver.Env
  ( HscEnv, hsc_dflags, hsc_NC, hsc_home_unit, hsc_HPT, hscUpdateHPT )
import GHC.Driver.Session (targetProfile)

import GHC.Types.Avail (AvailInfo(..))
import GHC.Types.Name (Name, mkExternalName, nameModule_maybe)
import GHC.Types.Name.Occurrence (OccName)
import GHC.Types.Fixity (Fixity)
import GHC.Types.Fixity.Env (mkIfaceFixCache)
import GHC.Types.Id (Id, mkVanillaGlobal, idType)
import GHC.Types.TyThing (TyThing(..))
import GHC.Types.Unique (mkUniqueGrimily)
import GHC.Core.Type (Type, tyConsOfType)
import GHC.Core.TyCo.Tidy (tidyTopType)
import GHC.Core.TyCon (tyConName)
import GHC.Types.Unique.Set (nonDetEltsUniqSet)
import GHC.Types.TypeEnv (typeEnvIds)

import GHC.Iface.Decl (tyThingToIfaceDecl)
import GHC.Iface.Make (mkIfaceExports)
import GHC.Iface.Binary
  ( writeBinIface, TraceBinIFace(..), CompressionIFace(..) )
import GHC.Iface.Load (readIface)
import GHC.Iface.Env (lookupNameCache)
import GHC.Iface.Errors.Ppr (readInterfaceErrorDiagnostic)
import GHC.IfaceToCore (typecheckIface)
import GHC.Tc.Utils.Monad (initIfaceCheck)
import GHC.Unit.Module.ModIface
  ( ModIface, mi_module, emptyFullModIface, set_mi_decls, set_mi_exports, set_mi_fixities
  , mi_final_exts, set_mi_final_exts, mkIfaceHashCache, mi_fix_fn, mi_hash_fn )
import GHC.Unit.Module.ModDetails (ModDetails(..))

import GHC.Unit.Home (homeUnitAsUnit)
import GHC.Unit.Home.ModInfo
  ( HomeModInfo(..), addHomeModInfoToHpt, emptyHomeModInfoLinkable, lookupHpt )
import GHC.Unit.Types (mkModule, unitString)
import GHC.Unit.Module (Module, ModuleName, mkModuleName, moduleName, moduleNameString, moduleUnit)

import GHC.Utils.Fingerprint (fingerprint0)
import GHC.Utils.Outputable (text, showSDocUnsafe)
import GHC.Types.SrcLoc (noSrcSpan)
import qualified GHC.Data.Maybe as MErr

import Control.Exception (bracket, evaluate)
import System.Mem.StableName (makeStableName)
import qualified Data.ByteString as BS
import Control.Monad (foldM, forM, unless)
import Control.Concurrent.MVar (MVar)
import Data.Unique (Unique, newUnique)
import GHC.Types.Name.Cache (NameCache(..), OrigNameCache)
import Control.Monad.IO.Class (MonadIO, liftIO)
import Data.Char (isDigit)
import Data.List (isPrefixOf, stripPrefix, nub, sort)
import Data.Word (Word64)
import qualified Data.Text as Text
import Codec.CBOR.Encoding (encodeListLen, encodeString)
import Codec.CBOR.Write (toStrictByteString)
import System.Directory (createDirectoryIfMissing, getTemporaryDirectory, removeFile, doesFileExist)
import System.IO (Handle, openBinaryTempFile, hClose, hIsClosed)
import System.FilePath (takeDirectory, (</>), (<.>))
import Tidepool.ExecutionSchema (Generation(..))

--------------------------------------------------------------------------------
-- Identifiers
--------------------------------------------------------------------------------

-- | @Val@ = value-binding ifaces (this Wave). @Lib@ = user decls (Wave 3b).
data SessionModuleKind = ValMod | LibMod deriving (Eq, Ord, Show)

-- | The ONE place a gen-versioned session module is represented. The
-- module-name string is produced ONLY by 'sessionModuleString' — no bare
-- @"Tidepool.Session.…"@ strings anywhere else (domain model §2, kills a class
-- of "wrong module string" bugs).
data SessionModule = SessionModule
  { smKind :: !SessionModuleKind
  , smGen  :: !Generation
  } deriving (Eq, Ord, Show)

sessionKindString :: SessionModuleKind -> String
sessionKindString ValMod = "Val"
sessionKindString LibMod = "Lib"

-- | @"Tidepool.Session.Val.G3"@. The single source of the module-name string.
sessionModuleString :: SessionModule -> String
sessionModuleString (SessionModule k (Generation g)) =
  "Tidepool.Session." ++ sessionKindString k ++ ".G" ++ show g

renderSessionModule :: SessionModule -> ModuleName
renderSessionModule = mkModuleName . sessionModuleString

-- | Inverse of 'sessionModuleString': parse @"Tidepool.Session.<Kind>.G<n>"@
-- back into a 'SessionModule'. 'Nothing' for any other string. The other half
-- of the invariant this module states (§ above) — every PARSE of a session
-- module string must go through here, just as every RENDER goes through
-- 'sessionModuleString'.
parseSessionModule :: String -> Maybe SessionModule
parseSessionModule s = do
  rest <- stripPrefix "Tidepool.Session." s
  (kind, rest') <- parseKind rest
  genStr <- stripPrefix ".G" rest'
  if not (null genStr) && all isDigit genStr
    then do
      generation <- foldM decimalDigit 0 genStr
      Just (SessionModule kind (Generation generation))
    else Nothing
  where
    decimalDigit :: Word64 -> Char -> Maybe Word64
    decimalDigit accumulated digit =
      let value = fromIntegral (fromEnum digit - fromEnum '0')
      in if accumulated <= (maxBound - value) `div` 10
          then Just (accumulated * 10 + value)
          else Nothing
    parseKind rest
      | Just rest' <- stripPrefix (sessionKindString ValMod) rest = Just (ValMod, rest')
      | Just rest' <- stripPrefix (sessionKindString LibMod) rest = Just (LibMod, rest')
      | otherwise = Nothing

-- | Reserved namespace, including malformed identities. This only refuses
-- source reconstruction; it never proves a session module's identity.
isReservedSessionModuleName :: String -> Bool
isReservedSessionModuleName = isPrefixOf "Tidepool.Session."

-- | True when a module name belongs to the Val session-kind — i.e.
-- @Tidepool.Session.Val.G<g>@ for any generation @g@. The one predicate every
-- "is this a repl-session value module" check must share (domain model §2).
isSessionValModule :: ModuleName -> Bool
isSessionValModule mn =
  ("Tidepool.Session." ++ sessionKindString ValMod ++ ".") `isPrefixOf` moduleNameString mn

-- | Path of the session @.hi@ this module's iface is written to / read from,
-- under @root@. E.g. @root/Tidepool/Session/Val/G3.hi@. (The dotted module name
-- becomes a directory path, matching GHC's own @hiDir@ layout, so the same path
-- is valid for both 'writeSessionIface' and the raw 'readIface' on inject.)
sessionHiPath :: FilePath -> SessionModule -> FilePath
sessionHiPath root sm = root </> dotsToSlashes (sessionModuleString sm) <.> "hi"
  where dotsToSlashes = map (\c -> if c == '.' then '/' else c)

--------------------------------------------------------------------------------
-- Session scope — what a turn brings into the fresh batch session
--------------------------------------------------------------------------------

-- | The session state a turn injects before compiling. @ssValIfaces@ are the
-- live @Val.G<g>@ modules to @readIface@+HPT-inject (domain model §7
-- @SessionScope@). Without values or exact owners the scope is inert: the normal one-shot eval path passes
-- 'emptySessionScope' (or @Nothing@) and nothing here fires.
data SessionScope = SessionScope
  { ssRoot      :: !FilePath          -- ^ dir the session @.hi@ files live under
  , ssValIfaces :: ![SessionModule]   -- ^ inject these (readIface raw -> HPT)
  , ssExactScope :: !(Maybe FilePath)
    -- ^ Explicit producer-owned source-free declaration scope.
  , ssIncarnation :: !(Maybe String)
    -- ^ This session's incarnation identity (the Rust @SessionId@, decimal
    -- text), when the caller has one. Session memo reuse within a compiler
    -- transaction requires the same identity; an absent identity never matches.
  } deriving (Show)

emptySessionScope :: SessionScope
emptySessionScope = SessionScope "" [] Nothing Nothing

isSessionScopeActive :: SessionScope -> Bool
isSessionScopeActive scope = not (null (ssValIfaces scope))
  || case ssExactScope scope of Just _ -> True; Nothing -> False

--------------------------------------------------------------------------------
-- mkThinSessionIface — synthesize a type-only iface from TyThings
--------------------------------------------------------------------------------

-- | Build a THIN 'ModIface' for a session module carrying the given
-- binders' type 'IfaceDecl's with default fixities. No @mi_extra_decls@, no unfoldings: there is
-- nothing for GHC to inline, so a reference to a session binder survives to
-- Core as a bare external @Var@.
--
-- Allocate the same external Names that GHC's interface symbol table would
-- resolve on read. An issuing compiler can then use this interface directly.
mkThinSessionIface :: HscEnv -> SessionModule -> [(OccName, Type)] -> IO ModIface
mkThinSessionIface hsc sm binders = mkThinSessionIfaceWithFixities hsc sm binders []

-- | Retain the exported binders' GHC-resolved fixities beside their types.
-- The interface still has no executable bodies or unfolding authority.
mkThinSessionIfaceWithFixities
  :: HscEnv -> SessionModule -> [(OccName, Type)] -> [(OccName, Fixity)] -> IO ModIface
mkThinSessionIfaceWithFixities hsc sm binders fixities = do
  unless (length (map fst binders) == length (nub (map fst binders)))
    (fail "session interface has duplicate exported binders")
  unless (length (map fst fixities) == length (nub (map fst fixities))
      && all (\(occurrence,_) -> length (filter ((== occurrence) . fst) binders) == 1) fixities)
    (fail "session fixity does not name one unique exported binder")
  let modl = mkModule (homeUnitAsUnit (hsc_home_unit hsc)) (renderSessionModule sm)
  named <- forM binders $ \(occ,ty) -> do
    name <- lookupNameCache (hsc_NC hsc) modl occ
    -- Interface-local type variables are encoded by OccName. The
    -- captured local sigma type has not passed through Core tidying.
    pure (name, AnId (mkVanillaGlobal name (tidyTopType ty)))
  let decls = [(fingerprint0, tyThingToIfaceDecl False tt) | (_,tt) <- named]
      exports = mkIfaceExports [Avail name | (name,_) <- named]
      base = emptyFullModIface modl
      -- GHC's setters only change the lists. The binary reader would also
      -- build these lookup functions for fixity and usage fingerprint queries.
      backend = (mi_final_exts base)
        {mi_fix_fn = mkIfaceFixCache fixities, mi_hash_fn = mkIfaceHashCache decls}
  pure $ set_mi_final_exts backend
       $ set_mi_fixities fixities
       $ set_mi_exports exports
       $ set_mi_decls decls base

-- | The external 'Name' a session value binder occupies: module
-- @Tidepool.Session.Val.G<g>@, the given 'OccName'. Its 'Translate.stableVarId'
-- (= @0xFE<<56 | fingerprintString("<module>:<occ>").hi64@) is the id a later
-- reference turn recomputes from the injected iface's external @Var@ — so the
-- bind turn and every reference turn agree on the same persistent-binding-store key. The
-- 'Unique' is irrelevant to that hash (it keys on module-name + occ strings
-- only), so a fixed seed is fine.
sessionBinderName :: HscEnv -> SessionModule -> OccName -> Name
sessionBinderName hsc sm occ =
  mkExternalName (mkUniqueGrimily 0) modl occ noSrcSpan
  where modl = mkModule (homeUnitAsUnit (hsc_home_unit hsc)) (renderSessionModule sm)

--------------------------------------------------------------------------------
-- writeSessionIface — serialize the thin iface to the session .hi
--------------------------------------------------------------------------------

-- | 'writeBinIface' the (thin) iface to @sessionHiPath root sm@, creating the
-- @Tidepool/Session/<Kind>@ directory if needed. THIN by construction: the
-- write profile carries no simplified-core because 'mkThinSessionIface' never
-- populated @mi_extra_decls@.
writeSessionIface :: HscEnv -> FilePath -> SessionModule -> ModIface -> IO ()
writeSessionIface hsc root sm iface = do
  let path = sessionHiPath root sm
  createDirectoryIfMissing True (takeDirectory path)
  writeSessionBytes hsc path iface

writeSessionBytes :: HscEnv -> FilePath -> ModIface -> IO ()
writeSessionBytes hsc = writeBinIface (targetProfile (hsc_dflags hsc)) QuietBinIFace NormalCompression

--------------------------------------------------------------------------------
-- injectSessionIface — read the thin .hi back into a fresh session's HPT
--------------------------------------------------------------------------------

-- | Inject a session module's @.hi@ into the current session as a normal HPT
-- home module. Read by RAW path ('readIface'), reconstruct via 'typecheckIface',
-- push its actual 'HomeModInfo' into the HPT and retain that allocation with
-- the captured bytes. Returns the updated 'HscEnv' without Finder publication.
--
-- The reconstructed @md_insts@ (if the iface carried any) become available to
-- importing modules through the HPT — see the module header on instance replay.
injectSessionIface :: MonadIO m => FilePath -> SessionModule -> HscEnv -> m HscEnv
injectSessionIface root sm hsc0 = fst <$> liftIO (injectSessionIfaceWithCapture root sm hsc0)

-- | The exact thin-interface bytes issued or consumed by this installation. This snapshot
-- proves a type dependency; it carries neither source nor executable Core.
data CapturedSessionInterface = CapturedSessionInterface Module ArtifactBytes
  (Maybe (ArtifactBytes, ArtifactBytes, [(String,String)])) (Char,MVar OrigNameCache) HomeModInfo !Unique

capturedSessionInterface :: CapturedSessionInterface -> (Module, BS.ByteString)
capturedSessionInterface (CapturedSessionInterface owner bytes _ _ _ _) = (owner, artifactBytes bytes)

capturedSessionInterfaceBody :: CapturedSessionInterface -> (Module, ArtifactBytes)
capturedSessionInterfaceBody (CapturedSessionInterface owner body _ _ _ _) = (owner,body)

-- The tuple preserves the existing issuer's package and nominal-requirement
-- sidecars alongside the decoded binding types. Absence grants no complete
-- value artifact; metadata-only injection can still use a bare interface.
capturedSessionInterfaceEvidence
  :: CapturedSessionInterface -> Maybe (BS.ByteString, BS.ByteString, [(String,String)])
capturedSessionInterfaceEvidence = fmap (\(packages,requirements,owners) ->
  (artifactBytes packages,artifactBytes requirements,owners)) . capturedSessionInterfaceEvidenceBodies

capturedSessionInterfaceEvidenceBodies :: CapturedSessionInterface -> Maybe (ArtifactBytes, ArtifactBytes, [(String,String)])
capturedSessionInterfaceEvidenceBodies (CapturedSessionInterface _ _ evidence _ _ _) = evidence

injectSessionIfaceWithCapture :: FilePath -> SessionModule -> HscEnv
  -> IO (HscEnv, CapturedSessionInterface)
injectSessionIfaceWithCapture root sm hsc0 = do
  (env, _, captured) <- injectSessionIfaceWithBindings root sm hsc0
  pure (env, captured)

-- Only the issuing operation can pair a fresh HMI with its bytes. GHC's
-- standard writer needs a path, but the issuer never has to decode that file.
issueSessionIfaceWithBindings
  :: FilePath -> SessionModule -> HscEnv -> [(OccName,Type)] -> [(OccName,Fixity)]
  -> (ArtifactBytes -> IO (BS.ByteString,BS.ByteString))
  -> IO (HscEnv,[Id],CapturedSessionInterface)
issueSessionIfaceWithBindings staging sm env binders fixities evidence = do
  iface <- mkThinSessionIfaceWithFixities env sm binders fixities
  createDirectoryIfMissing True staging
  body <- withSessionScratch staging $ \(path,handle) -> do
    hClose handle
    writeSessionBytes env path iface
    readSessionPayload interfaceLimit path
  (packages,requirements) <- evidence body
  packageBody <- sessionPayload sidecarLimit packages
  requirementBody <- sessionPayload sidecarLimit requirements
  (hydrated,identifiers,owner) <- installSessionIface sm env iface
  captured <- captureInjectedSessionInterface hydrated owner body
    (Just (packageBody,requirementBody,sessionNominalOwners hydrated identifiers))
  pure (hydrated,identifiers,captured)

interfaceLimit, sidecarLimit :: Int
interfaceLimit = 32 * 1024 * 1024
sidecarLimit = 4 * 1024 * 1024

readSessionPayload :: Int -> FilePath -> IO ArtifactBytes
readSessionPayload limit path = readFileAtMost path (limit + 1) >>= sessionPayload limit

sessionPayload :: Int -> BS.ByteString -> IO ArtifactBytes
sessionPayload limit bytes = do
  unless (not (BS.null bytes) && BS.length bytes <= limit)
    (fail "selected session value payload exceeds bounds or is empty")
  evaluate (captureArtifactBytes bytes)

withSessionScratch :: FilePath -> ((FilePath,Handle) -> IO a) -> IO a
withSessionScratch root = bracket (openBinaryTempFile root "tidepool-session-iface.hi")
  (\(path,handle) -> do
    closed <- hIsClosed handle
    unless closed (hClose handle)
    removeFile path)

-- Return the global identifiers reconstructed from these same captured bytes.
-- A caller substituting retained captures must use these identifiers, rather
-- than constructing a Core global from the module and occurrence spelling.
-- Injection supplies TYPE availability. Actual lexical imports go through
-- the compiler's source-admitted installation transition.
injectSessionIfaceWithBindings :: FilePath -> SessionModule -> HscEnv
  -> IO (HscEnv, [Id], CapturedSessionInterface)
injectSessionIfaceWithBindings root sm hsc0 = do
  let path = sessionHiPath root sm
  body <- readSessionPayload interfaceLimit path
  (hydrated,identifiers,owner) <- injectSessionBody sm hsc0 body
  packageExists <- doesFileExist (path ++ ".packages")
  requirementsExist <- doesFileExist (path ++ ".requirements")
  evidence <- if not packageExists && not requirementsExist then pure Nothing else do
    unless (packageExists && requirementsExist)
      (fail "selected session interface has incomplete value evidence")
    packages <- readSessionPayload sidecarLimit (path ++ ".packages")
    requirements <- readSessionPayload sidecarLimit (path ++ ".requirements")
    pure (Just (packages,requirements,sessionNominalOwners hydrated identifiers))
  captured <- captureInjectedSessionInterface hydrated owner body evidence
  pure (hydrated,identifiers,captured)

-- The hydration owner has already tied the complete interface closure. This
-- transition captures that installed allocation; it never decodes or typechecks.
captureHydratedSessionInterface :: SessionModule -> ModIface -> ArtifactBytes -> ArtifactBytes
  -> [(String,String)] -> HscEnv -> IO CapturedSessionInterface
captureHydratedSessionInterface sm iface body packages required environment = do
  let owner = mi_module iface
  unless (smKind sm == ValMod && owner == mkModule (homeUnitAsUnit (hsc_home_unit environment)) (renderSessionModule sm)
      && not (BS.null (artifactBytes packages)) && BS.length (artifactBytes packages) <= 4 * 1024 * 1024)
    (fail "hydrated session value has another owner or invalid package evidence")
  home <- maybe (fail "hydrated session value lost its installed HOME") pure
    (lookupHpt (hsc_HPT environment) (moduleName owner))
  selectedIdentity <- evaluate iface >>= makeStableName
  installedIdentity <- evaluate (hm_iface home) >>= makeStableName
  unless (mi_module (hm_iface home) == owner && selectedIdentity == installedIdentity)
    (fail "hydrated session value has another installed interface allocation")
  let actual = sessionNominalOwners environment (typeEnvIds (md_types (hm_details home)))
  unless (required == actual)
    (fail "hydrated session value nominal requirements differ from its hydrated types")
  let requirements = captureArtifactBytes (toStrictByteString
        (encodeListLen (fromIntegral (length actual))
          <> foldMap (\(unit,name) -> encodeListLen 2 <> encodeString (Text.pack unit) <> encodeString (Text.pack name)) actual))
  captureInjectedSessionInterface environment owner body (Just (packages,requirements,actual))

capturedSessionCompilerProduct :: CapturedSessionInterface -> ((Char,MVar OrigNameCache),HomeModInfo)
capturedSessionCompilerProduct (CapturedSessionInterface _ _ _ issuer home _) = (issuer,home)

sameCapturedSessionInterfaceOwner :: CapturedSessionInterface -> CapturedSessionInterface -> Bool
sameCapturedSessionInterfaceOwner (CapturedSessionInterface _ _ _ _ _ left)
    (CapturedSessionInterface _ _ _ _ _ right) = left == right

captureInjectedSessionInterface :: HscEnv -> Module -> ArtifactBytes
  -> Maybe (ArtifactBytes,ArtifactBytes,[(String,String)]) -> IO CapturedSessionInterface
captureInjectedSessionInterface environment owner body evidence = do
  home <- maybe (fail "captured session interface lost its actual HOME") pure
    (lookupHpt (hsc_HPT environment) (moduleName owner))
  unless (mi_module (hm_iface home) == owner) (fail "captured session interface has another HOME")
  identity <- newUnique
  pure (CapturedSessionInterface owner body evidence
    (nsUniqChar (hsc_NC environment),nsNames (hsc_NC environment)) home identity)

sessionNominalOwners :: HscEnv -> [Id] -> [(String,String)]
sessionNominalOwners env identifiers = sort . nub $
  [(unitString (moduleUnit owner),moduleNameString (moduleName owner))
  | binder <- identifiers,constructor <- nonDetEltsUniqSet (tyConsOfType (idType binder))
  , Just owner <- [nameModule_maybe (tyConName constructor)]
  , moduleUnit owner == homeUnitAsUnit (hsc_home_unit env)]

-- The file-backed session input path decodes once before installing and
-- capturing its compiler product. World inputs use the shared hydration knot.
injectSessionBody :: SessionModule -> HscEnv -> ArtifactBytes -> IO (HscEnv,[Id],Module)
injectSessionBody sm hsc0 body = do
  let modNm = renderSessionModule sm
      theMod = mkModule (homeUnitAsUnit (hsc_home_unit hsc0)) modNm
      bytes = artifactBytes body
  timing <- readTimingEnabled
  emitCount timing ("session_iface_decode_reads." ++ sessionModuleString sm) 1
  temporary <- getTemporaryDirectory
  readRes <- withSessionScratch temporary $ \(capturedPath,handle) -> do
    BS.hPut handle bytes
    hClose handle
    readIface (hsc_dflags hsc0) (hsc_NC hsc0) theMod capturedPath
  case readRes of
    MErr.Failed err -> ioError (userError ("injectSessionIface: readIface failed for "
      ++ sessionModuleString sm ++ ": " ++ showSDocUnsafe (readInterfaceErrorDiagnostic err)))
    MErr.Succeeded iface -> installSessionIface sm hsc0 iface

installSessionIface :: SessionModule -> HscEnv -> ModIface -> IO (HscEnv,[Id],Module)
installSessionIface sm env iface = do
  let owner = mkModule (homeUnitAsUnit (hsc_home_unit env)) (renderSessionModule sm)
  unless (mi_module iface == owner) (fail "injectSessionIface: captured interface has another owner")
  details <- initIfaceCheck (text "tidepool session inject") env (typecheckIface iface)
  let hmi = HomeModInfo iface details emptyHomeModInfoLinkable
  pure (hscUpdateHPT (addHomeModInfoToHpt hmi) env,typeEnvIds (md_types details),owner)

-- | Inject every live @Val.G<g>@ iface named by a 'SessionScope'. No-op (returns
-- the env unchanged) for an inert scope, so the normal eval path is unaffected.
injectSessionScope :: MonadIO m => SessionScope -> HscEnv -> m HscEnv
injectSessionScope scope hsc =
  fst <$> injectSessionScopeWithCaptures scope hsc

injectSessionScopeWithCaptures :: MonadIO m => SessionScope -> HscEnv
  -> m (HscEnv, [CapturedSessionInterface])
injectSessionScopeWithCaptures scope hsc = liftIO $
  foldM (\(env, captures) sm -> do
    (injected, captured) <- injectSessionIfaceWithCapture (ssRoot scope) sm env
    pure (injected, captured : captures)) (hsc, []) (ssValIfaces scope)

--------------------------------------------------------------------------------
-- Scaffold binder-name protocol — the eval-wrapper's reserved names
--------------------------------------------------------------------------------

-- | The scaffold-reserved binder a SESSION turn's wrapper compiles — never a
-- user's own binding name (it can't collide with one promoted into a later
-- turn's session-lib import). A one-shot eval's wrapper compiles
-- 'scaffoldOutputBase' instead; 'GhcPipeline.cpResultBinders' tries both, in
-- that order, to capture the bound value's type regardless of which wrapper
-- ran (see the resident-turn compiler path).
scaffoldTargetName :: String
scaffoldTargetName = "__result"

-- | The scaffold-reserved binder a prepared turn PROJECTS: the turn's effect
-- computation settled to its first constructor layer
-- (@Tidepool.Internal.Resume.settle scaffoldTargetName@), so the host reads
-- completion or suspension from one constructor without walking freer data.
-- Every turn template defines it beside 'scaffoldTargetName'; only a
-- prepared turn writes its artifact.
preparedScaffoldTargetName :: String
preparedScaffoldTargetName = "__prepared"

-- | The scaffold-reserved resume entry a prepared turn admits beside
-- 'preparedScaffoldTargetName': @__resume q x = settle (resumeLifted q x)@,
-- the one entry that re-enters a parked continuation with a lifted answer.
-- Projected as an auxiliary root; a template that omits it yields an
-- artifact whose suspensions the host refuses to park.
preparedResumeTargetName :: String
preparedResumeTargetName = "__resume"

-- | The scaffold-reserved generic apply entry a prepared turn admits beside
-- 'preparedResumeTargetName':
-- @__applyEntry f n = settle (f (I# n))@, the entry the host enters to apply
-- a rooted @Int -> Eff effects a@ closure to a bare unboxed argument (actor program
-- start, shutdown hooks, actor source, and green-thread bodies) without a
-- Core fragment to compile it into. Polymorphic in the settled result, so it
-- is not admitted as auxiliary-root evidence
-- ('Tidepool.ExecutionProjection.lowerAuxiliaryRootEvidence' excludes any
-- root whose result type has free type variables). Projected as an auxiliary
-- root beside 'preparedResumeTargetName'.
preparedApplyEntryTargetName :: String
preparedApplyEntryTargetName = "__applyEntry"

-- | The scaffold-reserved generic apply entry a prepared turn admits beside
-- 'preparedApplyEntryTargetName': @__applyValue f x = settle (f x)@, the
-- entry the host enters to apply a rooted handler closure to a rooted
-- request value (both retained Haskell values, neither bridged) without a
-- Core fragment to compile it into. Same polymorphism and evidence-interning
-- exclusion as 'preparedApplyEntryTargetName'.
preparedApplyValueTargetName :: String
preparedApplyValueTargetName = "__applyValue"

-- | Base name of the CBOR file(s) every Rust caller reads for the scaffold
-- target (@result.cbor@), and the Haskell binder name the ONE-SHOT eval
-- wrapper compiles (a later session turn's wrapper compiles
-- 'scaffoldTargetName' instead, but the emitted CBOR still uses this base).
scaffoldOutputBase :: String
scaffoldOutputBase = "result"

-- | The binder the eval template wraps the user's top-level expression in
-- (@eval_prep.rs@). Its inferred type is the type of the eval's result.
evalUserBinder :: String
evalUserBinder = "__user"
