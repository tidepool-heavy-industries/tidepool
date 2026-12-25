{-# LANGUAGE PatternSynonyms #-}
{-# LANGUAGE RankNTypes #-}
{-# LANGUAGE TypeApplications #-}
{-# LANGUAGE MagicHash #-}

module Tidepool.ExactHydration
  ( OriginalInterfaceArtifacts, newOriginalInterfaceArtifacts, newOriginalInterfaceArtifactsWithSessionCaptures
  , newOriginalInterfaceArtifactsWithSessionOutputs, newOriginalInterfaceArtifactsWithReader, newOriginalInterfaceArtifactsWithLookup
  , originalInterfaceBody, originalInterfaceBytes, originalInterfaceSha256, originalRetainedInterface, originalRetainedInterfaceCaptures, sameExactInterfaceIdentity
  , originalSessionInterfaces, originalProducedSessionInterfaces, serializeOriginalInterface
  , ExactIfaceArtifact(..)
  , ExactInterfaceOperations, exactInterfaceOperations, runExactInterfaceOperation
  , depanalSourceModules, freshExactContext, forkExactContext
  , PackageFinderFacts, packageInterfaceWays, newPackageFinderFacts, forkExactContextWithPackageFacts, retainClosedHomeContext, hydrateClosedSourceHomes
  , ExactContextForkFailure(..)
  , readExactIfaceArtifacts, readExactIfaceArtifactsWith
  , RequestIfaceDecoder, newRequestIfaceDecoder, newAdmissionIfaceDecoder, pruneRequestIfaceDecoder, readCapturedExactIfaceArtifacts
  , readCapturedExactIfaceClosureWithCheckedValues
  , hydrateExactScope, hydrateOriginalInterfaces, exactInterfaceSummary
  , HydratedInterfaceClosure, emptyHydratedInterfaceClosure, hydratedClosureAsCapturedInputs, selectHydratedInterfaceInputs, hydratedInterfaceProducts, mergeHydratedInterfaceClosures, hydrateInterfaceInputsWithPrior, admitCheckedValueInterface, admitCheckedValueInputs, closureSelectionInputs
  , PhaseHomeAuthority, hydrateInterfaceInputsForPhase, hydrateInterfaceInputsWithPriorForPhase
  , installCompletedInterfaceInputsForPhase, restoreCompletedInterfaceInputsForPhase, restoreHydratedInterfacePhase, bindHydratedInterfacePhase, bindAndMergeHydratedInterfacePhases, retainPhaseSelectedInterfaceInputs
  , advancePhaseHomeAuthority, advancePhaseAuthorityEnvironment, admitInjectedSessionPhase
  , HydratedExactInterfaces, hydrateInterfaceInputs, retainInstalledInterfaceInputs, hydratedExactEnvironment, hydratedExactInputs, hydratedExactInterfaces, hydratedOrdinaryInterfaces, restoreHydratedInterfaceEnvironment, hydratedInterfaceProduct
  , exactHomeInstancesFor, withExactHomeInstances, HomeInstanceInventory, homeInstanceInventory
  , CheckedValueImportAuthority
  , checkedValueOwner, noCheckedValueImports
  , checkedValueImportAuthorityFromCaptures, unionCheckedValueImports, admitsCheckedValueImport
  , readCheckedValueImportAuthority
  , CapturedInterfaceInputs, capturedInterfaceInputs, captureCompletedInterfaceInputs
  , selectCapturedInterfaceInputs, selectCapturedInterfaceOwners, mergeCapturedInterfaceInputs
  , capturedSessionInterfaceFor, checkCapturedSessionInterface
  , InterfaceInputFailure(..)
  , PhaseHomeOperation(..), PhaseHomeMetadata(..), PhaseHomeMembershipChange(..)
  , ChangedSessionAllocation(..), PhaseHomeConflictReason(..), phaseHomeMetadata
  , readVerifiedExactIfaceClosure
  , readVerifiedExactIfaceClosureWithCheckedValues, readVerifiedExactIfaceClosureWithCheckedValuesReader
  , selectVerifiedExactInterfaces
  , VerifiedExactInterface, verifiedInterfaceProducts, selectVerifiedExactInterfaceProducts, verifiedExactInterface, verifiedExactInterfaceBody
  , selectVerifiedValueInterfaces
  , checkedValueImportAuthorityFromVerified
  , CheckedTemplateInterface(..)
  , CheckedTemplateImports(..)
  , ProtectedTemplateImports, RenderedProtectedTemplateImports
  , captureProtectedTemplateImports, captureProtectedTemplateImportsAt, renderProtectedTemplateImports
  , GeneratedScaffoldRecipe, generatedScaffoldRecipe, generatedCheckingTemplateRecipe
  , generatedScaffoldRecipeWithProtectedImports, generatedCheckingTemplateRecipeWithProtectedImports
  , SegmentStorage(..)
  , generatedCheckingTemplateRecipeWithImportRendering, generatedTypedSegmentRecipeWithImportRendering
  , capturedResidentBody
  , generatedScaffoldRecipeWithImportRendering
  , ActivationPreviewTarget(..), validateActivationPreviewTarget, generatedActivationPreviewRecipe
  , CapturedGeneratedScaffoldSource, captureGeneratedScaffoldSource
  , capturedGeneratedScaffoldBytes, capturedGeneratedScaffoldText, capturedGeneratedScaffoldPath
  , capturedSourceImportOrigins
  , CapturedGeneratedImports, parseCapturedGeneratedImports
  , capturedGeneratedImportSource, capturedGeneratedImportFlags, capturedGeneratedImportSyntax
  , CapturedGeneratedImportOccurrence, capturedGeneratedImportOccurrences
  , capturedGeneratedImportOccurrenceSyntax, capturedGeneratedImportOccurrenceOrigin
  , permitsGeneratedScaffoldImport
  , GeneratedScaffoldImportAuthority, noGeneratedScaffoldImports, readGeneratedScaffoldImportAuthority
  , projectExactLexicalGraph
  ) where

import Tidepool.NameCacheIdentity (NameCacheIdentity, nameCacheIdentity, captureNameCacheIdentity)
import Tidepool.ExactHydration.Phase.Internal
import Tidepool.ArtifactBytes (ArtifactBytes, captureArtifactBytes, artifactBytes, artifactSha256)
import Tidepool.Timing (readTimingEnabled, emitCount, timeDetailPhase)
import Tidepool.TypedSegment.Types (GeneratedSegmentOperations, generatedSegmentQualifier)
import Tidepool.Session (SessionModule(..), SessionModuleKind(..), parseSessionModule, sessionModuleString, CapturedSessionInterface, capturedSessionInterfaceBody, capturedSessionInterface, capturedSessionInterfaceEvidence, capturedSessionInterfaceEvidenceBodies, capturedSessionCompilerProduct, sameCapturedSessionInterfaceOwner, captureHydratedSessionInterface)
import Control.Monad (forM, forM_, unless, foldM, when)
import Control.Concurrent.MVar (MVar, newMVar, modifyMVarMasked)
import Control.Concurrent (myThreadId)
import Control.Monad.IO.Class (liftIO)
import Data.Traversable (mapAccumM)
import Control.Exception
  ( Exception, IOException, SomeException, SomeAsyncException, bracket, try, fromException, throwIO, evaluate )
import Data.Char (isHexDigit, toLower)
import Data.Maybe (isJust)
import Data.List (mapAccumL, nub, sortOn)
import GHC.Data.Strict qualified as Strict
import qualified Data.ByteString as BS
import qualified Crypto.Hash.SHA256 as SHA256
import GHC.Driver.Env
  ( HscEnv(..), hscUpdateHPT, hscUpdateHPT_lazy, hscUpdateFlags, hptSomeThingsBelowUs, hsc_home_unit, hsc_home_unit_maybe, hsc_HPT, hscEPS, discardIC, hsc_all_home_unit_ids )
import GHC.Driver.Plugins
  ( Plugin(..), PluginWithArgs(..), Plugins(..), StaticPlugin(..), PluginRecompile(..), defaultPlugin )
import GHC.Tc.Types (TcGblEnv(..), ImportAvails(..))
import GHC.Tc.Utils.Monad (getTopEnv)
import GHC.Unit.Env (UnitEnv(..), HomeUnitEnv(..), ue_currentHomeUnitEnv)
import GHC.Unit.External (ExternalUnitCache(..), initExternalUnitCache, ExternalPackageState(eps_PIT)
  , scopePackageFamilies, importedOrphanFamilies)
import GHC.Unit.Module.Env (lookupModuleEnv, moduleEnvToList)
import GHC.Unit.Finder (initFinderCache)
import GHC.Unit.Finder.Types (FinderCache(..), InstalledFindResult(..))
import GHC.Driver.Config.Finder (FinderOpts(..), initFinderOpts)
import System.OsPath qualified as OsPath
import GHC.Driver.Env.KnotVars (emptyKnotVars)
import GHC.Unit.Home.ModInfo
  ( HomeModInfo(..), emptyHomeModInfoLinkable, emptyHomePackageTable, addToHpt
  , lookupHpt, eltsHpt, filterHpt, delFromHpt )
import GHC.Iface.Load (readIface, loadInterface, WhereFrom(..))
import GHC.Driver.Session (DynFlags, importPaths, ghcMode, GhcMode(CompManager), ways, xopt)
import GHC.Platform.Ways (Ways, fullWays)
import GHC.Driver.Config.Parser (initParserOpts)
import GHC.Driver.Ppr (showPpr)
import qualified GHC.Parser as Parser (parseHeader, parseModule)
import GHC.Parser.Lexer (ParseResult(..), initParserState, unP, getPsErrorMessages)
import GHC.Types.Error (isEmptyMessages)
import GHC.Data.StringBuffer (stringToStringBuffer)
import GHC.Data.FastString (mkFastString, fsLit)
import Data.IORef (IORef, newIORef, readIORef, modifyIORef', atomicModifyIORef')
import GHC.IfaceToCore (typecheckIface)
import GHC.Tc.Utils.Monad (initIfaceCheck, initIfaceLoad)
import GHC.Unit.Module (Module, ModuleName, installedModuleEq, moduleName, moduleUnit, moduleNameString, mkModule, mkModuleName)
import GHC.Unit.Module.Graph
  ( ModuleGraph, ModuleGraphNode(..), NodeKey(..), ModNodeKeyWithUid(..)
  , mgModSummaries', mkModuleGraph )
import GHC.Unit.Module.Location
  ( pattern ModLocation, ModLocation(OsPathModLocation, ml_hi_file_ospath, ml_dyn_hi_file_ospath)
  , ml_hs_file, ml_hi_file, ml_dyn_hi_file, ml_obj_file, ml_dyn_obj_file, ml_hie_file )
import GHC.Unit.Module.ModSummary (ModSummary(..))
import GHC.Types.SourceFile (HscSource(..))
import GHC.Types.SourceText (sl_fs)
import GHC.Types.PkgQual (PkgQual(..), RawPkgQual(..))
import GHC.Types.SrcLoc (Located, unLoc, getLoc, SrcSpan(..), srcSpanStartLine, mkRealSrcLoc, getBufSpan, bufSpanStart, bufSpanEnd, bufPos)
import GHC.Types.Avail (availNames)
import GHC.Types.Name (Name, nameModule, nameModule_maybe, nameOccName)
import GHC.Types.Name.Occurrence (occNameString)
import Tidepool.DependencyEvidence (sourceEvidenceWithFingerprint, dependencySourceSha256)
import qualified Data.Text as Text
import qualified Data.Text.Encoding as TextEncoding
import GHC (Ghc, GhcPs, ParsedModule(..), getSession, setSession, depanal)
import GHC.LanguageExtensions.Type qualified as LangExt
import GHC.Driver.Monad (reifyGhc, reflectGhc)
import GHC.Unit.Module.ModDetails (ModDetails(..))
import GHC.Core.InstEnv (instEnvElts, is_dfun_name, mkInstEnv)
import GHC.Core.FamInstEnv (fi_axiom, extendFamInstEnvList)
import GHC.Core.Coercion.Axiom (coAxiomName)
import GHC.Parser.Annotation (getLocA)
import Language.Haskell.Syntax (HsModule(..))
import GHC.Hs (ImportDecl(..), ImportDeclQualifiedStyle(..))
import GHC.Unit.Module.Deps (dep_orphs, dep_finsts, dep_direct_mods)
import GHC.Unit.Home (homeUnitAsUnit, homeUnitId, isHomeUnit, isHomeUnitDefinite)
import GHC.Unit.Types (GenWithIsBoot(..), InstalledModuleWithIsBoot, UnitId)
import Language.Haskell.Syntax.ImpExp (IsBootInterface(..))
import GHC.Utils.Fingerprint (fingerprint0, fingerprintByteString, fingerprintString)
import GHC.Unit.Module.ModIface (ModIface, mi_module, mi_extra_decls, mi_exports, mi_insts, mi_fam_insts, mi_deps, mi_iface_hash, mi_orphan, mi_final_exts, mi_hsc_src)
import GHC.Builtin.Names (gHC_PRIM)
import Tidepool.FatIface (readPackageInterface)
import Tidepool.FatIface.Internal (withCapturedIface)
import Tidepool.FatIface.Internal qualified as Shared
import Tidepool.ResumePackage (resolveResumeInterface)
import GHC.Unit.Types (unitString, unitIdString, stringToUnit, toUnitId, GenUnit(RealUnit), Definite(Definite))
import Tidepool.FinalizedModule (FinalizedModule, finalizedHomeModInfo, CompletedModuleInterface, completedModuleInterfaceFinalized, completedModuleInterfaceHome, sameCompletedModuleInterfaceOwner, captureFinalizedInterface, finalizedInterfaceNameCache, homeInterfaceUsageOwners)
import Tidepool.FinalizedModule.Internal (serializeOriginalInterface)
import qualified GHC.Data.Maybe as MErr
import GHC.Utils.Outputable (text, ppr, showSDocOneLine, defaultSDocContext)
import Numeric (showHex)
import System.Directory (canonicalizePath, makeAbsolute)
import GHC.Fingerprint.Type (Fingerprint)
import System.IO (fixIO)
import System.Mem.StableName (StableName, makeStableName, hashStableName)
import System.Timeout (timeout)
import GHC.Stack (HasCallStack, callStack, prettyCallStack)
import GHC.Clock (getMonotonicTimeNSec)
import GHC.Exts (keepAlive#)
import GHC.IO (IO(..))
import Tidepool.ExtractUtil (trySynchronous)
import Tidepool.Logging (Logger, LogLevel(LogTrace, LogWarn), LogValue(..), loggerEnabled, readLogger, newLogger, logEvent, logTrace)
import Tidepool.TurnSource (preambleImportMarker, ImportOrigin(..), ImportRendering, importRenderingSource, importRenderingOrigins)
import Tidepool.ImportSyntax
  ( ImportDescriptor, describeImport, CapturedImportSyntax, captureImportSyntax
  , ImportOccurrence, capturedImportOccurrences, importOccurrenceId, importOccurrenceDescriptor
  , DriverImportSyntax, driverParsedModule, driverImportOccurrences )
import qualified Data.Set as Set
import qualified Data.Map.Strict as Map

-- An artifact is advisory until its bytes and GHC module identity have been
-- checked in the transaction that consumes it. Requirements cover the exact
-- implementation closure and are checked by the caller before hydration.
data ExactIfaceArtifact = ExactIfaceArtifact
  { exactUnit :: String
  , exactModule :: String
  , exactPath :: FilePath
  , exactSha256 :: String
  , exactRequirements :: [(String, String)]
  } deriving (Eq, Show)

sameExactInterfaceIdentity :: ExactIfaceArtifact -> ExactIfaceArtifact -> Bool
sameExactInterfaceIdentity left right =
  (exactUnit left,exactModule left,exactSha256 left,exactRequirements left)
    == (exactUnit right,exactModule right,exactSha256 right,exactRequirements right)

-- The compiler owner supplies its guarded runner, rather than an ambient
-- HscEnv. Every operation borrows that owner's fixed package facts with empty
-- home visibility. The runner also rejects use after release or during another
-- operation; this capability creates no separate lifetime or interpreter owner.
newtype ExactInterfaceOperations = ExactInterfaceOperations
  (forall result. (HscEnv -> IO result) -> IO result)

exactInterfaceOperations
  :: (forall result. Ghc result -> IO result) -> [FilePath] -> ExactInterfaceOperations
exactInterfaceOperations run includes = ExactInterfaceOperations $ \operation -> run $ do
  current <- getSession
  let selected = hscUpdateHPT_lazy (const emptyHomePackageTable) current
        { hsc_mod_graph = mkModuleGraph []
        , hsc_targets = []
        , hsc_type_env_vars = emptyKnotVars
        }
      configured = hscUpdateFlags (\flags -> flags { importPaths = includes }) selected
  setSession configured
  liftIO (operation configured)

runExactInterfaceOperation :: ExactInterfaceOperations -> (HscEnv -> IO result) -> IO result
runExactInterfaceOperation (ExactInterfaceOperations run) = run

-- Checked value modules are injected in dependency order after the lexical
-- graph is installed. Their verified identities authorize source imports at
-- that earlier boundary without exposing implementation-only originals.
newtype CheckedValueImportAuthority = CheckedValueImportAuthority (Set.Set (String, String))

newtype CapturedInterfaceInputs = CapturedInterfaceInputs
  (Map.Map (String, String) (VerifiedExactInterface, [ExactIfaceArtifact]))

data InterfaceInputFailure
  = InterfaceInputConflict (String,String)
  | InterfaceInputMissing (String,String)
  | InterfaceInputSelectionMismatch (String,String)
  | InterfaceInputDependenciesMissing (String,String) [(String,String)]
  | InterfaceSessionAliasMismatch (String,String)
  | InterfaceNameCacheMismatch
  | InterfaceHydratedHomeMissing (String,String)
  | InterfaceHydratedHomeMismatch (String,String)
  | InterfaceUnownedThinHome (String,String)
  | InterfacePhaseHomeConflict (String,String) PhaseHomeConflictReason
  | InterfaceCompletedOwnerConflict (String,String)
  deriving (Eq,Show)
instance Exception InterfaceInputFailure

data PhaseHomeOperation
  = SelectPreKnotHome
  | RestoreCompletedPhase
  | BindHydratedPhase
  | ProjectOrdinaryHomes
  | InjectSessionPhase
  | PreservePhaseHomes
  | RetainInstalledHomes
  | RestoreHydratedEnvironment
  | SelectHydratedHome
  | SelectPhaseDependencies
  deriving (Eq,Show)

data PhaseHomeMetadata = PhaseHomeMetadata
  { phaseHomeOwner :: (String,String)
  , phaseHomeSourceKind :: HscSource
  , phaseHomeFingerprint :: Fingerprint
  } deriving (Eq,Show)

data PhaseHomeMembershipChange = PhaseHomeAdded | PhaseHomeRemoved
  deriving (Eq,Show)

data ChangedSessionAllocation = InterfaceOnly | DetailsOnly | InterfaceAndDetails
  deriving (Eq,Show)

-- These facts describe the failed check without inspecting any additional
-- interface or details allocations.
data PhaseHomeConflictReason
  = PhaseHomeMetadataMismatch
      { phaseConflictOperation :: PhaseHomeOperation
      , phaseConflictExpected :: PhaseHomeMetadata
      , phaseConflictObserved :: PhaseHomeMetadata
      }
  | PhaseHomeSourceKindMismatch PhaseHomeOperation HscSource
  | PhaseHomeZeroFingerprint PhaseHomeOperation
  | PhaseHomeBootConflict PhaseHomeOperation
  | PhaseHomeCheckedValueOwnerRequired PhaseHomeOperation
  | PhaseHomeDecodedValueAlreadyAdmitted PhaseHomeOperation
  | PhaseHomeInterfaceAllocationChanged PhaseHomeOperation
  | PhaseHomeDetailsAllocationChanged PhaseHomeOperation
  | PhaseHomeSessionAllocationChanged PhaseHomeOperation ChangedSessionAllocation
  | PhaseHomeAllocationChanged
      { phaseConflictOperation :: PhaseHomeOperation
      , phaseConflictExpected :: PhaseHomeMetadata
      , phaseConflictObserved :: PhaseHomeMetadata
      }
  | PhaseHomeMembershipChanged PhaseHomeOperation PhaseHomeMembershipChange
  deriving (Eq,Show)

phaseHomeMetadata :: HomeModInfo -> PhaseHomeMetadata
phaseHomeMetadata = phaseHomeInterfaceMetadata . hm_iface

phaseHomeInterfaceMetadata :: ModIface -> PhaseHomeMetadata
phaseHomeInterfaceMetadata iface =
  let owner = mi_module iface
  in PhaseHomeMetadata (unitString (moduleUnit owner),moduleNameString (moduleName owner))
       (mi_hsc_src iface) (mi_iface_hash (mi_final_exts iface))

-- Assembly selects already admitted products, rather than decoding another
-- inventory or reconstructing ownership from a digest. Conflicts apply to this
-- selected namespace; unrelated retained alternatives are not arguments here.
capturedInterfaceInputs :: [VerifiedExactInterface] -> Either InterfaceInputFailure CapturedInterfaceInputs
capturedInterfaceInputs selected = do
  case selected of
    [] -> pure ()
    VerifiedExactInterface _ _ _ issuer:rest ->
      unless (all (\(VerifiedExactInterface _ _ _ actual) -> actual == issuer) rest)
        (Left InterfaceNameCacheMismatch)
  let groups = Map.fromListWith (++)
        [((exactUnit artifact,exactModule artifact),[verified]) | verified <- selected
          , let (artifact,_) = verifiedExactInterface verified]
      owners = Map.keysSet groups
  rows <- forM (Map.toAscList groups) $ \(key,products) -> case products of
    [] -> Left (InterfaceInputMissing key)
    first:rest -> do
      let (artifact,_) = verifiedExactInterface first
      unless (all (\other -> sameExactInterfaceIdentity artifact (fst (verifiedExactInterface other))) rest)
        (Left (InterfaceInputConflict key))
      let missing = filter (`Set.notMember` owners) (exactRequirements artifact)
      unless (null missing) (Left (InterfaceInputDependenciesMissing key missing))
      chosen <- foldM (preferCompilerProduct key) first rest
      pure (key,(chosen,nub (map (fst . verifiedExactInterface) products)))
  pure (CapturedInterfaceInputs (Map.fromList rows))

preferCompilerProduct :: (String,String) -> VerifiedExactInterface -> VerifiedExactInterface
  -> Either InterfaceInputFailure VerifiedExactInterface
preferCompilerProduct key left@(VerifiedExactInterface _ leftProduct _ leftIssuer)
    right@(VerifiedExactInterface _ rightProduct _ rightIssuer) = do
  unless (leftIssuer == rightIssuer) (Left InterfaceNameCacheMismatch)
  case (leftProduct,rightProduct) of
    (CompletedHomeInterface first,CompletedHomeInterface second)
      | sameCompletedInterfaceOwner first second -> Right left
      | otherwise -> Left (InterfaceCompletedOwnerConflict key)
    (CompletedHomeInterface (SessionHomeInterface capture),DecodedCheckedValueInterface _ _ packages) -> do
      _ <- checkCapturedSessionInterface (fst (verifiedExactInterface right)) (verifiedExactInterfaceBody right) packages capture
      Right left
    (DecodedCheckedValueInterface _ _ packages,CompletedHomeInterface (SessionHomeInterface capture)) -> do
      _ <- checkCapturedSessionInterface (fst (verifiedExactInterface left)) (verifiedExactInterfaceBody left) packages capture
      Right right
    (CompletedHomeInterface _,_) -> Right left
    (_,CompletedHomeInterface _) -> Right right
    (DecodedCheckedValueInterface first _ firstPackages,DecodedCheckedValueInterface second _ secondPackages)
      | first == second && firstPackages == secondPackages -> Right left
      | otherwise -> Left (InterfaceSessionAliasMismatch key)
    (DecodedCheckedValueInterface {},_) -> Right left
    (_,DecodedCheckedValueInterface {}) -> Right right
    _ -> Right left

-- The session injection owner carries authenticated bytes and its actual
-- decoded HMI/NameCache together. A receiving alias can change no identity.
capturedSessionProducts :: [(ExactIfaceArtifact,CapturedSessionInterface)] -> Either InterfaceInputFailure [VerifiedExactInterface]
capturedSessionProducts captures = forM captures (\(artifact,capture) -> do
    let (owner,body) = capturedSessionInterfaceBody capture
        (issuer,home) = capturedSessionCompilerProduct capture
    unless (owner == mkModule (stringToUnit (exactUnit artifact)) (mkModuleName (exactModule artifact))
        && artifactSha256 body == exactSha256 artifact && mi_module (hm_iface home) == owner)
      (Left (InterfaceSessionAliasMismatch (exactUnit artifact,exactModule artifact)))
    pure (VerifiedExactInterface artifact (CompletedHomeInterface (SessionHomeInterface capture)) body issuer))

captureCompletedInterfaceInputs :: HscEnv -> HydratedInterfaceClosure
  -> [(ExactIfaceArtifact,CapturedSessionInterface)] -> [CompletedModuleInterface]
  -> IO HydratedInterfaceClosure
captureCompletedInterfaceInputs environment previous captures finalized = do
  let finalizedGroups = Map.fromListWith (++)
        [((unitString (moduleUnit owner),moduleNameString (moduleName owner)),[completed])
        | completed <- finalized,let owner = mi_module (hm_iface (completedModuleInterfaceHome completed))]
  forM_ (Map.toAscList finalizedGroups) $ \(key,owners) -> case owners of
    first:rest -> unless (all (sameCompletedModuleInterfaceOwner first) rest)
      (throwIO (InterfaceCompletedOwnerConflict key))
    [] -> pure ()
  sessions <- either throwIO pure (capturedSessionProducts captures)
  produced <- forM finalized $ \completed -> do
    let original = completedModuleInterfaceFinalized completed
        home = completedModuleInterfaceHome completed
        owner = mi_module (hm_iface home)
        issuer = finalizedInterfaceNameCache original
    unless (issuer == expectedCache) (throwIO InterfaceNameCacheMismatch)
    body <- captureFinalizedInterface original
    let artifact = ExactIfaceArtifact (unitString (moduleUnit owner)) (moduleNameString (moduleName owner))
          ("<completed-type>/" ++ moduleNameString (moduleName owner)) (artifactSha256 body)
          (homeInterfaceUsageOwners environment (hm_iface home))
    pure (VerifiedExactInterface artifact (CompletedHomeInterface (FinalizedHomeInterface completed)) body issuer)
  -- Only this completion owner may replace a hydrated original allocation.
  -- The replacement must preserve all exact interface facts and receiving aliases.
  CapturedInterfaceInputs rows <- either throwIO pure (hydratedClosureAsCapturedInputs previous)
  replaced <- foldM (\current fresh@(VerifiedExactInterface artifact _ body issuer) -> do
    let key = (exactUnit artifact,exactModule artifact)
    case Map.lookup key current of
      Just (VerifiedExactInterface oldArtifact (CompletedHomeInterface HydratedOriginalInterface{}) oldBody oldCache,aliases) -> do
        unless (oldCache == expectedCache && issuer == expectedCache) (throwIO InterfaceNameCacheMismatch)
        unless (sameExactInterfaceIdentity oldArtifact artifact && artifactSha256 oldBody == artifactSha256 body
            && all (sameExactInterfaceIdentity artifact) aliases) (throwIO (InterfaceInputConflict key))
        pure (Map.insert key (fresh,aliases) current)
      _ -> pure current) rows produced
  CapturedInterfaceInputs combined <- either throwIO pure
    (capturedInterfaceInputs (map fst (Map.elems replaced) ++ sessions ++ produced))
  let aliased = CapturedInterfaceInputs (Map.mapWithKey
        (\key (verified,aliases) -> (verified,nub (aliases ++ maybe [] snd (Map.lookup key replaced)))) combined)
  completedInputsAsHydratedClosure environment aliased
  where
    expectedCache = nameCacheIdentity (hsc_NC environment)

selectCapturedInterfaceInputs :: CapturedInterfaceInputs -> [ExactIfaceArtifact]
  -> Either InterfaceInputFailure CapturedInterfaceInputs
selectCapturedInterfaceInputs allInputs@(CapturedInterfaceInputs captured) roots = do
  forM_ roots $ \artifact -> do
    if checkedValueOwner artifact
      then either (const (Left (InterfaceInputSelectionMismatch (exactUnit artifact,exactModule artifact))))
        (const (Right ())) (selectVerifiedValueInterfaces allInputs [artifact])
      else either (const (Left (InterfaceInputSelectionMismatch (exactUnit artifact,exactModule artifact))))
        (const (Right ())) (selectVerifiedExactInterfaceProducts allInputs [artifact])
  selected <- close Map.empty [(exactUnit root,exactModule root) | root <- roots]
  pure (CapturedInterfaceInputs selected)
  where
    close selected [] = Right selected
    close selected (key:pending)
      | Map.member key selected = close selected pending
      | otherwise = case Map.lookup key captured of
          Nothing -> Left (InterfaceInputMissing key)
          Just row@(verified,_) -> let (artifact,_) = verifiedExactInterface verified
            in close (Map.insert key row selected) (exactRequirements artifact ++ pending)

selectCapturedInterfaceOwners :: CapturedInterfaceInputs -> [(String,String)]
  -> Either InterfaceInputFailure CapturedInterfaceInputs
selectCapturedInterfaceOwners inputs@(CapturedInterfaceInputs captured) owners = do
  roots <- forM owners $ \owner -> case Map.lookup owner captured of
    Just (verified,_) -> Right (fst (verifiedExactInterface verified))
    Nothing -> Left (InterfaceInputMissing owner)
  selectCapturedInterfaceInputs inputs roots

-- Borrow the actual successful session issuer when another selected role
-- refers to the same value. A decoded copy cannot issue this association.
capturedSessionInterfaceFor :: CapturedInterfaceInputs -> ExactIfaceArtifact -> ArtifactBytes -> ArtifactBytes
  -> Either InterfaceInputFailure (Maybe CapturedSessionInterface)
capturedSessionInterfaceFor inputs artifact body packages = do
  CapturedInterfaceInputs selected <- selectCapturedInterfaceInputs inputs [artifact]
  case Map.lookup (exactUnit artifact,exactModule artifact) selected of
    Just (VerifiedExactInterface _ (CompletedHomeInterface (SessionHomeInterface capture)) _ _,_) ->
      Just <$> checkCapturedSessionInterface artifact body packages capture
    Just _ -> Right Nothing
    Nothing -> Left (InterfaceInputMissing (exactUnit artifact,exactModule artifact))

-- Borrowing preserves the actual issuer while checking every selected value
-- input fact. Equal interface bytes cannot replace another package obligation.
checkCapturedSessionInterface :: ExactIfaceArtifact -> ArtifactBytes -> ArtifactBytes
  -> CapturedSessionInterface -> Either InterfaceInputFailure CapturedSessionInterface
checkCapturedSessionInterface artifact body packages capture = do
  let key = (exactUnit artifact,exactModule artifact)
      (owner,actualBody) = capturedSessionInterfaceBody capture
  unless (owner == mkModule (stringToUnit (exactUnit artifact)) (mkModuleName (exactModule artifact))
      && actualBody == body && artifactSha256 body == exactSha256 artifact)
    (Left (InterfaceSessionAliasMismatch key))
  case capturedSessionInterfaceEvidenceBodies capture of
    Just (actualPackages,_,required)
      | actualPackages == packages, required == exactRequirements artifact -> Right capture
    _ -> Left (InterfaceSessionAliasMismatch key)

mergeCapturedInterfaceInputs :: [CapturedInterfaceInputs] -> Either InterfaceInputFailure CapturedInterfaceInputs
mergeCapturedInterfaceInputs inputs = do
  CapturedInterfaceInputs selected <- capturedInterfaceInputs (concatMap verifiedInterfaceProducts inputs)
  let aliases = Map.unionsWith (++) [Map.map snd rows | CapturedInterfaceInputs rows <- inputs]
  pure (CapturedInterfaceInputs (Map.mapWithKey
    (\key (verified,known) -> (verified,nub (known ++ Map.findWithDefault [] key aliases))) selected))

readVerifiedExactIfaceClosure
  :: HscEnv -> [ExactIfaceArtifact] -> IO (Either String CapturedInterfaceInputs)
readVerifiedExactIfaceClosure = readVerifiedExactIfaceClosureWith (BS.readFile . exactPath)

readVerifiedExactIfaceClosureWith :: (ExactIfaceArtifact -> IO BS.ByteString)
  -> HscEnv -> [ExactIfaceArtifact] -> IO (Either String CapturedInterfaceInputs)
readVerifiedExactIfaceClosureWith readInput = readVerifiedExactIfaceClosureUsing (readVerifiedOneWith readInput)

readVerifiedExactIfaceClosureUsing :: (HscEnv -> ExactIfaceArtifact -> IO (Either String VerifiedExactInterface))
  -> HscEnv -> [ExactIfaceArtifact] -> IO (Either String CapturedInterfaceInputs)
readVerifiedExactIfaceClosureUsing readInterface env artifacts = fmap (CapturedInterfaceInputs . Map.fromList
  . map (\verified -> let (artifact,_) = verifiedExactInterface verified
      in ((exactUnit artifact,exactModule artifact),(verified,[artifact]))))
  <$> readExactIfaceArtifactsUsing readInterface env artifacts

readVerifiedExactIfaceClosureWithCheckedValues
  :: HscEnv -> [ExactIfaceArtifact] -> [ExactIfaceArtifact]
  -> IO (Either String CapturedInterfaceInputs)
readVerifiedExactIfaceClosureWithCheckedValues = readVerifiedExactIfaceClosureWithCheckedValuesReader (BS.readFile . exactPath)

readVerifiedExactIfaceClosureWithCheckedValuesReader :: (ExactIfaceArtifact -> IO BS.ByteString)
  -> HscEnv -> [ExactIfaceArtifact] -> [ExactIfaceArtifact]
  -> IO (Either String CapturedInterfaceInputs)
readVerifiedExactIfaceClosureWithCheckedValuesReader readInput = readVerifiedExactIfaceClosureWithCheckedValuesUsing (readVerifiedOneWith readInput)

readVerifiedExactIfaceClosureWithCheckedValuesUsing :: (HscEnv -> ExactIfaceArtifact -> IO (Either String VerifiedExactInterface))
  -> HscEnv -> [ExactIfaceArtifact] -> [ExactIfaceArtifact]
  -> IO (Either String CapturedInterfaceInputs)
readVerifiedExactIfaceClosureWithCheckedValuesUsing readInterface env originals values
  | any (not . checkedValueOwner) values = pure (Left "checked value import has another owner")
  | length (map key values) /= Set.size (Set.fromList (map key values)) =
      pure (Left "duplicate checked value owner")
  | otherwise = do
      let originalKeys = Set.fromList (map key originals)
          inputs = originals ++ [value | value <- values, key value `Set.notMember` originalKeys]
      verified <- readVerifiedExactIfaceClosureUsing readInterface env inputs
      case verified of
        Left reason -> pure (Left reason)
        Right (CapturedInterfaceInputs captured) -> do
          aliases <- forM values $ \value -> case Map.lookup (key value) captured of
            Just (verified,known)
              | value `elem` known -> pure (Right (key value,(verified,known)))
              | let (original,_) = verifiedExactInterface verified
              , exactSha256 value == exactSha256 original
              , exactRequirements value == [] || exactRequirements value == exactRequirements original -> do
                  -- The closed original supplies the type dependency proof.
                  -- Verify this protected value's separate capture before its
                  -- path becomes an alias for those exact original bytes.
                  alias <- readInterface env value
                  pure ((\_ -> (key value,(verified,value:known))) <$> alias)
            _ -> pure (Left "checked value alias conflicts with its captured original")
          pure $ do
            additions <- sequence aliases
            Right (CapturedInterfaceInputs (Map.union (Map.fromList additions) captured))
  where key artifact = (exactUnit artifact,exactModule artifact)

-- Requirements are validated in the complete captured closure. A later
-- dependency-ordered injection may select one value whose type mentions
-- another original without rereading or weakening that original proof.
selectVerifiedExactInterfaces
  :: CapturedInterfaceInputs -> [ExactIfaceArtifact]
  -> Either String [(ExactIfaceArtifact, ModIface)]
selectVerifiedExactInterfaces (CapturedInterfaceInputs captured) artifacts =
  mapM select artifacts
  where
    select artifact = case Map.lookup (exactUnit artifact,exactModule artifact) captured of
      Just (verified,aliases) | artifact `elem` aliases -> Right (artifact,snd (verifiedExactInterface verified))
      _ -> Left "requested exact interface differs from its verified closure"

-- The admitted TYPE product keeps authenticated bytes and decoded Names with
-- their actual issuer. Its logical input alias is never a filesystem grant.
data CompletedInterfaceOwner
  = HydratedOriginalInterface !(StableName HomeModInfo) !HomeModInfo
  | SessionHomeInterface !CapturedSessionInterface
  | FinalizedHomeInterface !CompletedModuleInterface

makeHydratedOriginalInterface :: HomeModInfo -> IO CompletedInterfaceOwner
makeHydratedOriginalInterface home = do
  actual <- evaluate home
  identity <- makeStableName actual
  pure (HydratedOriginalInterface identity actual)

completedInterfaceHome :: CompletedInterfaceOwner -> HomeModInfo
completedInterfaceHome (HydratedOriginalInterface _ home) = home
completedInterfaceHome (SessionHomeInterface capture) = snd (capturedSessionCompilerProduct capture)
completedInterfaceHome (FinalizedHomeInterface original) = completedModuleInterfaceHome original

sameCompletedInterfaceOwner :: CompletedInterfaceOwner -> CompletedInterfaceOwner -> Bool
sameCompletedInterfaceOwner (HydratedOriginalInterface left _) (HydratedOriginalInterface right _) = left == right
sameCompletedInterfaceOwner (SessionHomeInterface left) (SessionHomeInterface right) =
  sameCapturedSessionInterfaceOwner left right
sameCompletedInterfaceOwner (FinalizedHomeInterface left) (FinalizedHomeInterface right) =
  sameCompletedModuleInterfaceOwner left right
sameCompletedInterfaceOwner _ _ = False

data CapturedCompilerInterface = DecodedTypeInterface !ModIface
  | DecodedCheckedValueInterface !SessionModule !ModIface !ArtifactBytes
  | CompletedHomeInterface !CompletedInterfaceOwner

-- Called only after the owning reader has authenticated the checked-value role
-- and package token. A value-shaped module name alone cannot issue this product.
admitCheckedValueInterface :: ArtifactBytes -> VerifiedExactInterface -> Either String VerifiedExactInterface
admitCheckedValueInterface packages (VerifiedExactInterface artifact product' body issuer) = do
  selected <- maybe (Left "checked value interface has another owner") Right (parseSessionModule (exactModule artifact))
  unless (checkedValueOwner artifact && not (BS.null (artifactBytes packages)))
    (Left "checked value interface lacks its authenticated package evidence")
  case product' of
    CompletedHomeInterface (SessionHomeInterface capture) -> do
      _ <- either (Left . show) Right (checkCapturedSessionInterface artifact body packages capture)
      pure (VerifiedExactInterface artifact product' body issuer)
    CompletedHomeInterface _ -> Left "checked value interface has another completed owner"
    DecodedTypeInterface iface -> pure (VerifiedExactInterface artifact
      (DecodedCheckedValueInterface selected iface packages) body issuer)
    DecodedCheckedValueInterface _ iface existingPackages -> do
      unless (existingPackages == packages) (Left "checked value interface has conflicting package evidence")
      pure (VerifiedExactInterface artifact (DecodedCheckedValueInterface selected iface packages) body issuer)

-- The caller supplies the admitted checked-value row's captured package token.
-- Replacing its compiler product must retain every already-verified alias.
admitCheckedValueInputs :: CapturedInterfaceInputs -> [(ExactIfaceArtifact,ArtifactBytes)]
  -> Either String CapturedInterfaceInputs
admitCheckedValueInputs = foldM admit
  where
    admit (CapturedInterfaceInputs captured) (artifact,packages) = do
      let key = (exactUnit artifact,exactModule artifact)
      (verified,aliases) <- maybe (Left "checked value lacks its captured interface") Right
        (Map.lookup key captured)
      unless (sameExactInterfaceIdentity artifact (fst (verifiedExactInterface verified)))
        (Left "checked value differs from its admitted interface identity")
      owned <- admitCheckedValueInterface packages verified
      pure (CapturedInterfaceInputs (Map.insert key (owned,aliases) captured))

data VerifiedExactInterface = VerifiedExactInterface !ExactIfaceArtifact CapturedCompilerInterface !ArtifactBytes
  !NameCacheIdentity

verifiedExactInterface :: VerifiedExactInterface -> (ExactIfaceArtifact,ModIface)
verifiedExactInterface (VerifiedExactInterface artifact product' _ _) = (artifact,case product' of
  DecodedTypeInterface iface -> iface
  DecodedCheckedValueInterface _ iface _ -> iface
  CompletedHomeInterface owner -> hm_iface (completedInterfaceHome owner))

verifiedInterfaceProducts :: CapturedInterfaceInputs -> [VerifiedExactInterface]
verifiedInterfaceProducts (CapturedInterfaceInputs captured) = map fst (Map.elems captured)

verifiedExactInterfaceBody :: VerifiedExactInterface -> ArtifactBytes
verifiedExactInterfaceBody (VerifiedExactInterface _ _ body _) = body

selectVerifiedExactInterfaceProducts :: CapturedInterfaceInputs -> [ExactIfaceArtifact]
  -> Either String [VerifiedExactInterface]
selectVerifiedExactInterfaceProducts (CapturedInterfaceInputs captured) = mapM select
  where
    select artifact = case Map.lookup (exactUnit artifact,exactModule artifact) captured of
      Just (VerifiedExactInterface _ product' body issuer,aliases) | artifact `elem` aliases ->
        Right (VerifiedExactInterface artifact product' body issuer)
      _ -> Left "requested exact interface differs from its verified closure"

-- Completed-value wire inputs bind bytes and selected exported Names. Their
-- type requirements come from this complete verified closure, including
-- worker-issued values created earlier in the same compiled cell.
selectVerifiedValueInterfaces
  :: CapturedInterfaceInputs -> [ExactIfaceArtifact]
  -> Either String [(ExactIfaceArtifact, ModIface)]
selectVerifiedValueInterfaces (CapturedInterfaceInputs captured) artifacts = mapM select artifacts
  where
    select artifact = case Map.lookup (exactUnit artifact,exactModule artifact) captured of
      Just (verified,aliases)
        | let (original,iface) = verifiedExactInterface verified
        , checkedValueOwner artifact
        , any (\alias -> exactPath alias == exactPath artifact
            && exactSha256 alias == exactSha256 artifact) aliases
        , exactRequirements artifact == [] || exactRequirements artifact == exactRequirements original ->
            Right (original,iface)
      _ -> Left "completed value input differs from its verified closure"

checkedValueImportAuthorityFromVerified
  :: CapturedInterfaceInputs -> [ExactIfaceArtifact]
  -> Either String CheckedValueImportAuthority
checkedValueImportAuthorityFromVerified closure artifacts
  | any (not . checkedValueOwner) artifacts = Left "checked value import has another owner"
  | otherwise = CheckedValueImportAuthority . Set.fromList
      . map (\(artifact, _) -> (exactUnit artifact, exactModule artifact))
      <$> selectVerifiedValueInterfaces closure artifacts

checkedValueOwner :: ExactIfaceArtifact -> Bool
checkedValueOwner artifact = checkedValueModuleOwner (exactUnit artifact) (exactModule artifact)

checkedValueModuleOwner :: String -> String -> Bool
checkedValueModuleOwner unit name = unit == "main" && case parseSessionModule name of
  Just owner -> smKind owner == ValMod && sessionModuleString owner == name
  Nothing -> False

noCheckedValueImports :: CheckedValueImportAuthority
noCheckedValueImports = CheckedValueImportAuthority Set.empty

-- Captures come from the actual session injection owner. Merely observing a
-- value-shaped name in an interface inventory or HPT cannot issue this proof.
checkedValueImportAuthorityFromCaptures
  :: [CapturedSessionInterface] -> Either String CheckedValueImportAuthority
checkedValueImportAuthorityFromCaptures captures = do
  owners <- mapM checked captures
  pure (CheckedValueImportAuthority (Set.fromList owners))
  where
    checked capture =
      let (owner,_) = capturedSessionInterface capture
          name = moduleNameString (moduleName owner)
          unit = unitString (moduleUnit owner)
      in if checkedValueModuleOwner unit name then Right (unit,name)
        else Left "injected checked value capture has another owner"

unionCheckedValueImports :: CheckedValueImportAuthority -> CheckedValueImportAuthority
  -> CheckedValueImportAuthority
unionCheckedValueImports (CheckedValueImportAuthority left) (CheckedValueImportAuthority right) =
  CheckedValueImportAuthority (Set.union left right)

admitsCheckedValueImport :: CheckedValueImportAuthority -> Module -> Bool
admitsCheckedValueImport (CheckedValueImportAuthority owners) owner =
  (unitString (moduleUnit owner),moduleNameString (moduleName owner)) `Set.member` owners

-- A protected turn producer records the compiler's import before authored
-- bytes are inserted. The resulting capability belongs to one rendered
-- target, not to the support module's name or to the surrounding scope.
data CheckedTemplateInterface = CheckedTemplateInterface
  { templateInterfaceUnit :: String
  , templateInterfaceModule :: String
  , templateInterfaceSha256 :: String
  , templateInterfaceImports :: [(String,String)]
  } deriving (Eq, Show)

-- Direct roots authorize imports written in a protected template. The graph
-- supplies only the sealed transitive support needed by those roots.
data CheckedTemplateImports = CheckedTemplateImports
  { checkedTemplateRoots :: [(String,String)]
  , checkedTemplateGraph :: [CheckedTemplateInterface]
  } deriving (Eq, Show)

data ProtectedTemplateImport = ProtectedTemplateImport
  { protectedImportModule :: String
  , protectedImportLine :: Int
  , protectedImportOffset :: Int
  , protectedImportSource :: String
  , protectedImportShape :: TemplateImportShape
  }

data ProtectedTemplateImports = ProtectedTemplateImports String Bool [ProtectedTemplateImport]

data RenderedProtectedTemplateImports = RenderedProtectedTemplateImports
  { renderedProtectedSource :: String
  , renderedProtectedOccurrences :: [(String,Int,Int,String,TemplateImportShape)]
  }

data GeneratedScaffoldRecipe = GeneratedScaffoldRecipe FilePath String BS.ByteString Int
  [(CheckedTemplateInterface,Int,TemplateImportShape)] [CheckedTemplateInterface]
  GeneratedScaffoldInstanceScope GeneratedScaffoldPurpose [(Int,Int,ImportOrigin)]
  deriving (Eq)

newtype TemplateImportShape = TemplateImportShape ImportDescriptor
  deriving (Eq)

instance Show TemplateImportShape where
  show _ = "TemplateImportShape"

-- A private executable contributes no declarations of its own. The compiler
-- retained the source identity, consumed HOME imports and instance witnesses
-- in place of a generated interface. Witnesses confer no lexical imports.
data ActivationPreviewTarget
  = InterfacePreviewTarget (String,String)
  | PrivatePreviewTarget (String,String) BS.ByteString [(String,String)] [(String,String)] [(String,String)]
  deriving (Eq,Show)

data GeneratedScaffoldInstanceScope = ImportedTemplateInstances | OriginalPreviewInstances ActivationPreviewTarget
  deriving (Eq)

data GeneratedScaffoldPurpose
  = NativeTurnTemplate
  | CheckingCellTemplate
  | TypedSegmentTemplate GeneratedSegmentOperations SegmentStorage
  deriving (Eq, Show)

data SegmentStorage = FileSegment | ResidentSegment deriving (Eq, Show)

scaffoldPath :: GeneratedScaffoldPurpose -> FilePath -> IO FilePath
scaffoldPath (TypedSegmentTemplate _ ResidentSegment) = makeAbsolute
scaffoldPath _ = canonicalizePath

generatedScaffoldQualifier :: GeneratedScaffoldPurpose -> ModuleName
generatedScaffoldQualifier (TypedSegmentTemplate operations _) = generatedSegmentQualifier operations
generatedScaffoldQualifier _ = mkModuleName "TidepoolResume"

isTypedSegmentPurpose :: GeneratedScaffoldPurpose -> Bool
isTypedSegmentPurpose TypedSegmentTemplate{} = True
isTypedSegmentPurpose _ = False

instance Show GeneratedScaffoldRecipe where
  show (GeneratedScaffoldRecipe path name _ line interfaces _ _ role _) =
    "GeneratedScaffoldRecipe " ++ show (path,name,line,interfaces,role)

-- parseHeader can return imports in reverse. Walk physical order once
-- per source, counting decoded characters (including tabs) independently of
-- logical LINE mappings. Repeated imports can start on the same line.
data TemplateCursor = TemplateCursor !Int !Int !Int String

templateStart :: String -> TemplateCursor
templateStart = TemplateCursor 0 1 0

seekTemplate :: (Int -> Int -> Int -> Ordering) -> TemplateCursor -> Maybe TemplateCursor
seekTemplate compareSite = advance
  where
    advance cursor@(TemplateCursor position line column source) = case compareSite position line column of
      EQ -> Just cursor
      GT -> Nothing
      LT -> case source of
        [] -> Nothing
        '\n':rest -> advance (TemplateCursor (position+1) (line+1) 0 rest)
        _:rest -> advance (TemplateCursor (position+1) line (column+1) rest)

captureProtectedTemplateImports :: DynFlags -> String -> Either String ProtectedTemplateImports
captureProtectedTemplateImports = captureProtectedTemplateImportsAt preambleImportMarker

captureProtectedTemplateImportsAt :: String -> DynFlags -> String -> Either String ProtectedTemplateImports
captureProtectedTemplateImportsAt marker flags source = do
  markerLine <- case lines marker of
    [line] -> Right line
    _ -> Left "protected template insertion marker must occupy one physical line"
  let sourceLines = zip [1..] (lines source)
      insertionBoundaries = [line | (line,textLine) <- sourceLines, textLine == markerLine]
      -- Only the reserved pragma slot precedes the header. Blanking it leaves
      -- every physical character/newline in place; parseHeader stops before
      -- declaration/body slots and does not inspect generated body syntax.
      headerSource = Text.unpack (Text.replace "{{CELL_PRAGMAS}}"
        (Text.replicate (length ("{{CELL_PRAGMAS}}" :: String)) " ") (Text.pack source))
  parsed <- case unP Parser.parseHeader (initParserState (initParserOpts flags)
      (stringToStringBuffer headerSource) (mkRealSrcLoc (mkFastString "<protected-template>") 1 1)) of
    PFailed _ -> Left "GHC could not parse the protected template header"
    POk _ header -> Right header
  let sourceLength = length source
      invalid = "protected template import leaves its captured source"
      physical located = do
        (start,end) <- case getBufSpan (getLocA located) of
          Strict.Just span' -> Right (bufPos (bufSpanStart span'),bufPos (bufSpanEnd span'))
          Strict.Nothing -> Left "protected template import lacks its physical range"
        unless (0 <= start && start < end && end <= sourceLength) (Left invalid)
        pure (start,(end,unLoc located))
      capture cursor (start,(end,declaration)) = do
        next@(TemplateCursor _ line column remaining) <- maybe (Left invalid) Right
          (seekTemplate (\position _ _ -> compare position start) cursor)
        let owner = moduleNameString (unLoc (ideclName declaration))
            imported = take (end-start) remaining
        shape <- TemplateImportShape <$> either (Left . show) Right (describeImport declaration)
        pure (next,ProtectedTemplateImport owner line column imported shape)
  spans <- mapM physical (hsmodImports (unLoc parsed))
  (_,occurrences) <- mapAccumM capture (templateStart source) (sortOn fst spans)
  case insertionBoundaries of
    [] -> pure (ProtectedTemplateImports source False occurrences)
    [boundary]
      | all (\occurrence -> protectedImportLine occurrence
          + length (filter (== '\n') (protectedImportSource occurrence)) < boundary) occurrences ->
          pure (ProtectedTemplateImports source True occurrences)
      | otherwise -> Left "protected template import follows its mutable insertion marker"
    _ -> Left "protected template repeats its mutable insertion marker"

renderProtectedTemplateImports :: Int -> ProtectedTemplateImports -> Either String RenderedProtectedTemplateImports
renderProtectedTemplateImports linePrefix (ProtectedTemplateImports source hasBoundary occurrences)
  | linePrefix < 0 = Left "protected template line prefix is negative"
  | linePrefix > 0 && not hasBoundary =
      Left "protected template line mapping requires its mutable insertion marker"
  | otherwise = Right (RenderedProtectedTemplateImports source
      [(protectedImportModule occurrence, protectedImportLine occurrence + linePrefix, protectedImportOffset occurrence,
        protectedImportSource occurrence, protectedImportShape occurrence)
      | occurrence <- occurrences])

generatedScaffoldRecipe :: DynFlags -> CheckedTemplateImports -> String -> String -> FilePath -> String
  -> IO (Either String GeneratedScaffoldRecipe)
generatedScaffoldRecipe = generatedScaffoldRecipeFor NativeTurnTemplate

generatedCheckingTemplateRecipe :: DynFlags -> CheckedTemplateImports -> String -> String -> FilePath -> String
  -> IO (Either String GeneratedScaffoldRecipe)
generatedCheckingTemplateRecipe = generatedScaffoldRecipeFor CheckingCellTemplate

generatedCheckingTemplateRecipeWithProtectedImports :: DynFlags -> CheckedTemplateImports
  -> RenderedProtectedTemplateImports -> String -> String -> FilePath -> String
  -> IO (Either String GeneratedScaffoldRecipe)
generatedCheckingTemplateRecipeWithProtectedImports = generatedScaffoldRecipeWithProtectedImportsFor CheckingCellTemplate

generatedScaffoldRecipeFor :: GeneratedScaffoldPurpose -> DynFlags -> CheckedTemplateImports -> String -> String -> FilePath -> String
  -> IO (Either String GeneratedScaffoldRecipe)
generatedScaffoldRecipeFor purpose flags imports protectedTemplate rendered path name =
  case captureProtectedTemplateImports flags protectedTemplate >>= renderProtectedTemplateImports 0 of
    Left message -> pure (Left message)
    Right mapped -> generatedScaffoldRecipeWithProtectedImportsFor purpose flags imports mapped
      protectedTemplate rendered path name

generatedScaffoldRecipeWithProtectedImports :: DynFlags -> CheckedTemplateImports
  -> RenderedProtectedTemplateImports -> String -> String -> FilePath -> String
  -> IO (Either String GeneratedScaffoldRecipe)
generatedScaffoldRecipeWithProtectedImports = generatedScaffoldRecipeWithProtectedImportsFor NativeTurnTemplate

generatedScaffoldRecipeWithProtectedImportsFor :: GeneratedScaffoldPurpose -> DynFlags -> CheckedTemplateImports
  -> RenderedProtectedTemplateImports -> String -> String -> FilePath -> String
  -> IO (Either String GeneratedScaffoldRecipe)
generatedScaffoldRecipeWithProtectedImportsFor purpose flags
    imports mapped protectedTemplate rendered path name =
  generatedScaffoldRecipeWithOriginsFor purpose flags imports mapped protectedTemplate rendered [] path name

generatedScaffoldRecipeWithImportRendering :: DynFlags -> CheckedTemplateImports
  -> RenderedProtectedTemplateImports -> String -> ImportRendering -> FilePath -> String
  -> IO (Either String GeneratedScaffoldRecipe)
generatedScaffoldRecipeWithImportRendering = generatedScaffoldRecipeWithRenderingFor NativeTurnTemplate

generatedCheckingTemplateRecipeWithImportRendering :: DynFlags -> CheckedTemplateImports
  -> RenderedProtectedTemplateImports -> String -> ImportRendering -> FilePath -> String
  -> IO (Either String GeneratedScaffoldRecipe)
generatedCheckingTemplateRecipeWithImportRendering = generatedScaffoldRecipeWithRenderingFor CheckingCellTemplate

generatedTypedSegmentRecipeWithImportRendering :: SegmentStorage -> GeneratedSegmentOperations -> DynFlags
  -> CheckedTemplateImports -> RenderedProtectedTemplateImports -> String -> ImportRendering -> FilePath -> String
  -> IO (Either String GeneratedScaffoldRecipe)
generatedTypedSegmentRecipeWithImportRendering storage operations =
  generatedScaffoldRecipeWithRenderingFor (TypedSegmentTemplate operations storage)

generatedScaffoldRecipeWithRenderingFor :: GeneratedScaffoldPurpose -> DynFlags -> CheckedTemplateImports
  -> RenderedProtectedTemplateImports -> String -> ImportRendering -> FilePath -> String
  -> IO (Either String GeneratedScaffoldRecipe)
generatedScaffoldRecipeWithRenderingFor purpose flags imports mapped protected rendering =
  generatedScaffoldRecipeWithOriginsFor purpose flags imports mapped protected
    (importRenderingSource rendering) (importRenderingOrigins rendering)

generatedScaffoldRecipeWithOriginsFor :: GeneratedScaffoldPurpose -> DynFlags -> CheckedTemplateImports
  -> RenderedProtectedTemplateImports -> String -> String -> [(Int,Int,ImportOrigin)] -> FilePath -> String
  -> IO (Either String GeneratedScaffoldRecipe)
generatedScaffoldRecipeWithOriginsFor purpose _flags
    (CheckedTemplateImports roots interfaces) mapped protectedTemplate rendered origins path name = do
  canonical <- scaffoldPath purpose path
  let compilerImport = "import qualified \"tidepool-resume\" Tidepool.Internal.Resume as "
        ++ moduleNameString (generatedScaffoldQualifier purpose)
      bytes = TextEncoding.encodeUtf8 (Text.pack rendered)
      mappedSource = renderedProtectedSource mapped
      mappedOccurrences = renderedProtectedOccurrences mapped
      mappedFor interface =
        [occurrence | occurrence@(owner,_,_,source,_) <- mappedOccurrences
        , owner == templateInterfaceModule interface, source /= compilerImport]
      compilerImportLines = [line | (_,line,_,source,_) <- mappedOccurrences, source == compilerImport]
      invalid = "checked template interface import is missing, duplicated, or changed"
      mappedOccurrence cursor (_,line,offset,source,_) = do
        next@(TemplateCursor first _ _ remaining) <- maybe (Left invalid) Right
          (seekTemplate (\_ row column -> compare row line <> compare column offset) cursor)
        let width = length source
        unless (take width remaining == source) (Left invalid)
        pure (next,(first,first+width,ProtectedTemplate))
      renderedLength = length rendered
  pure $ do
    unless (mappedSource == protectedTemplate)
      (Left "protected template occurrence map belongs to another source")
    (_,protectedOrigins) <- mapAccumM mappedOccurrence (templateStart rendered) mappedOccurrences
    insertedOrigins <- forM origins $ \(start,end,origin) -> do
      unless (start >= 0 && end > start && end <= renderedLength)
        (Left "rendered import occurrence leaves its captured source")
      pure (start,end,origin)
    let census = sortOn (\(start,_,_) -> start) (protectedOrigins ++ insertedOrigins)
    unless (and [end <= next | ((_,end,_),(next,_,_)) <- zip census (drop 1 census)])
      (Left "rendered import occurrences overlap")
    let rootSet = Set.fromList roots
        graphOwners = [(templateInterfaceUnit interface,templateInterfaceModule interface) | interface <- interfaces]
    unless (length roots == Set.size rootSet && all (`elem` graphOwners) roots)
      (Left "checked template roots are duplicated or leave their sealed graph")
    let selected = [(interface,line,shape) | interface <- interfaces
          , (templateInterfaceUnit interface,templateInterfaceModule interface) `Set.member` rootSet
          , (_,line,_,_,shape) <- mappedFor interface]
        key interface = (templateInterfaceUnit interface,templateInterfaceModule interface)
        graph = Map.fromList [(key interface,interface) | interface <- interfaces]
        reachable seen [] = Right (Map.elems seen)
        reachable seen (owner:rest)
          | Map.member owner seen = reachable seen rest
          | otherwise = do
              interface <- maybe (Left "checked template graph is incomplete") Right (Map.lookup owner graph)
              reachable (Map.insert owner interface seen) (templateInterfaceImports interface ++ rest)
    unless (Map.size graph == length interfaces) (Left "duplicate checked template interface")
    closure <- reachable Map.empty [key interface | (interface,_,_) <- selected]
    case (purpose,compilerImportLines) of
      (TypedSegmentTemplate _ _,[line]) -> Right (GeneratedScaffoldRecipe canonical name bytes line selected closure ImportedTemplateInstances purpose census)
      (NativeTurnTemplate,[line]) -> Right (GeneratedScaffoldRecipe canonical name bytes line selected closure ImportedTemplateInstances purpose census)
      (CheckingCellTemplate,[]) -> Right (GeneratedScaffoldRecipe canonical name bytes 0 selected closure ImportedTemplateInstances purpose census)
      _ -> Left "generated scaffold support import differs from its template role"

validateActivationPreviewTarget :: [CheckedTemplateInterface] -> ActivationPreviewTarget -> Either String ()
validateActivationPreviewTarget interfaces target = case target of
  InterfacePreviewTarget original -> unless (Set.member original owners)
    (Left "activation preview lacks its sealed original target")
  PrivatePreviewTarget original source imports orphans families -> do
    unless (fst original == "main" && Set.notMember original owners)
      (Left "activation preview private target conflicts with its original graph")
    unless (BS.length source == 32)
      (Left "activation preview private target has an invalid source digest")
    unless (all (`Set.member` owners) imports && all ((== "main") . fst) imports)
      (Left "activation preview private import leaves its original graph")
    when (original `elem` orphans || original `elem` families)
      (Left "activation preview private target contributes its own instances")
    let valid text = not (null text) && '\0' `notElem` text
    unless (all (\(unit,name) -> valid unit && valid name) (original : imports ++ orphans ++ families))
      (Left "invalid activation preview private owner")
    forM_ [imports,orphans,families] $ \values ->
      unless (Set.size (Set.fromList values) == length values)
        (Left "duplicate activation preview private dependency")
  where
    owners = Set.fromList [(templateInterfaceUnit input,templateInterfaceModule input) | input <- interfaces]

-- Only the activation admission supplies this complete original instance
-- graph. Its synthetic edges affect GHC's instance traversal without exposing
-- any original lexical name or permitting an authored source import.
generatedActivationPreviewRecipe :: DynFlags -> [CheckedTemplateInterface] -> ActivationPreviewTarget -> String -> String -> FilePath -> String
  -> IO (Either String GeneratedScaffoldRecipe)
generatedActivationPreviewRecipe flags interfaces originalTarget protectedTemplate rendered path name = do
  let roots = [(templateInterfaceUnit interface,templateInterfaceModule interface) | interface <- interfaces]
      imports = CheckedTemplateImports roots interfaces
  recipe <- generatedScaffoldRecipe flags imports protectedTemplate rendered path name
  pure $ do
    original <- recipe
    let GeneratedScaffoldRecipe canonical target bytes line selected _ _ role census = original
        owners = Set.fromList [(templateInterfaceUnit interface,templateInterfaceModule interface)
          | interface <- interfaces]
    unless (all (all (`Set.member` owners) . templateInterfaceImports) interfaces)
      (Left "activation preview edge leaves its original instance graph")
    validateActivationPreviewTarget interfaces originalTarget
    pure (GeneratedScaffoldRecipe canonical target bytes line selected interfaces (OriginalPreviewInstances originalTarget) role census)

data CapturedGeneratedScaffoldSource = CapturedGeneratedScaffoldSource FilePath GeneratedSourceBody
  [(Int,Int,ImportOrigin)]

data GeneratedSourceBody = CheckedFile !BS.ByteString | ResidentBody !ArtifactBytes

capturedResidentBody :: CapturedGeneratedScaffoldSource -> Maybe ArtifactBytes
capturedResidentBody (CapturedGeneratedScaffoldSource _ (ResidentBody body) _) = Just body
capturedResidentBody _ = Nothing

capturedGeneratedScaffoldBytes :: CapturedGeneratedScaffoldSource -> BS.ByteString
capturedGeneratedScaffoldBytes (CapturedGeneratedScaffoldSource _ (CheckedFile bytes) _) = bytes
capturedGeneratedScaffoldBytes (CapturedGeneratedScaffoldSource _ (ResidentBody body) _) = artifactBytes body

-- Both backings carry exactly the UTF-8 bytes issued by the recipe.
capturedGeneratedScaffoldText :: CapturedGeneratedScaffoldSource -> Text.Text
capturedGeneratedScaffoldText = TextEncoding.decodeUtf8 . capturedGeneratedScaffoldBytes

capturedGeneratedScaffoldPath :: CapturedGeneratedScaffoldSource -> FilePath
capturedGeneratedScaffoldPath (CapturedGeneratedScaffoldSource path _ _) = path

-- Call only after the root's effective flags and compile-purpose policy have
-- been admitted. Parsing does not load interfaces or execute finite TH syntax.
-- The resulting raw AST is retained for demand analysis and driver matching.
data CapturedGeneratedImports = CapturedGeneratedImports
  CapturedGeneratedScaffoldSource DynFlags CapturedImportSyntax [CapturedGeneratedImportOccurrence]

data CapturedGeneratedImportOccurrence = CapturedGeneratedImportOccurrence ImportOccurrence ImportOrigin

parseCapturedGeneratedImports :: DynFlags -> CapturedGeneratedScaffoldSource
  -> Either String CapturedGeneratedImports
parseCapturedGeneratedImports flags captured@(CapturedGeneratedScaffoldSource path _ _) =
  case unP Parser.parseModule parser of
    PFailed state -> Left (parseDiagnostics state)
    POk state parsed -> do
      unless (isEmptyMessages (getPsErrorMessages state))
        (Left (parseDiagnostics state))
      origins <- capturedSourceImportOrigins captured parsed
      syntax <- either (Left . show) Right (captureImportSyntax parsed)
      occurrences <- associate (capturedImportOccurrences syntax) origins
      pure (CapturedGeneratedImports captured flags syntax occurrences)
  where
    parseDiagnostics state = showPpr flags (getPsErrorMessages state)
    parser = initParserState (initParserOpts flags)
      (stringToStringBuffer (Text.unpack (capturedGeneratedScaffoldText captured)))
      (mkRealSrcLoc (mkFastString path) 1 1)
    associate [] [] = Right []
    associate (occurrence:occurrences) (origin:origins) =
      (CapturedGeneratedImportOccurrence occurrence origin :) <$> associate occurrences origins
    associate _ _ = Left "captured generated imports lost their checked origin association"

capturedGeneratedImportSource :: CapturedGeneratedImports -> CapturedGeneratedScaffoldSource
capturedGeneratedImportSource (CapturedGeneratedImports source _ _ _) = source

capturedGeneratedImportFlags :: CapturedGeneratedImports -> DynFlags
capturedGeneratedImportFlags (CapturedGeneratedImports _ flags _ _) = flags

capturedGeneratedImportSyntax :: CapturedGeneratedImports -> CapturedImportSyntax
capturedGeneratedImportSyntax (CapturedGeneratedImports _ _ syntax _) = syntax

capturedGeneratedImportOccurrences :: CapturedGeneratedImports -> [CapturedGeneratedImportOccurrence]
capturedGeneratedImportOccurrences (CapturedGeneratedImports _ _ _ occurrences) = occurrences

capturedGeneratedImportOccurrenceSyntax :: CapturedGeneratedImportOccurrence -> ImportOccurrence
capturedGeneratedImportOccurrenceSyntax (CapturedGeneratedImportOccurrence occurrence _) = occurrence

capturedGeneratedImportOccurrenceOrigin :: CapturedGeneratedImportOccurrence -> ImportOrigin
capturedGeneratedImportOccurrenceOrigin (CapturedGeneratedImportOccurrence _ origin) = origin

capturedSourceImportOrigins :: CapturedGeneratedScaffoldSource -> Located (HsModule GhcPs)
  -> Either String [ImportOrigin]
capturedSourceImportOrigins (CapturedGeneratedScaffoldSource _ _ census) parsed = do
  checked <- forM (hsmodImports (unLoc parsed)) $ \located -> do
    (start,end) <- case getBufSpan (getLocA located) of
      Strict.Just span' -> Right (bufPos (bufSpanStart span'),bufPos (bufSpanEnd span'))
      Strict.Nothing -> Left "parsed source import lacks a physical range"
    case [(origin,index) | (index,(first,last',origin)) <- zip [0::Int ..] census
        , first <= start, end <= last'] of
      [(origin,index)] -> Right (origin,index)
      _ -> Left "parsed source import differs from its rendered origin census"
  unless (sortOn id (map snd checked) == [0..length census-1])
    (Left "rendered source import census has an unused or repeated occurrence")
  pure (map fst checked)

captureGeneratedScaffoldSource :: GeneratedScaffoldRecipe -> FilePath -> IO (Either String CapturedGeneratedScaffoldSource)
captureGeneratedScaffoldSource (GeneratedScaffoldRecipe path _ expected _ _ _ _ purpose census) requested = do
  canonical <- scaffoldPath purpose requested
  body <- case purpose of
    TypedSegmentTemplate _ ResidentSegment -> pure (ResidentBody (captureArtifactBytes expected))
    _ -> CheckedFile <$> BS.readFile canonical
  let source = CapturedGeneratedScaffoldSource path body census
  pure $ if canonical == path && capturedGeneratedScaffoldBytes source == expected
    then Right source
    else Left "generated scaffold target differs from its protected recipe"

-- Interface-only template edges never enter the native/source replay inventory.
data GeneratedScaffoldImportAuthority = GeneratedScaffoldImportAuthority
  [(Module,Fingerprint,SrcSpan,ExactIfaceArtifact)]
  [(ExactIfaceArtifact,[(String,String)])]
  [(Module,Fingerprint,[(String,String)])]
  [OriginalPreviewOrphans]

data OriginalPreviewOrphans = OriginalPreviewOrphans Module Fingerprint [Module] PreviewFamilyScope
data PreviewFamilyScope = ImportedFamilies | PrivateFamilies [Module]

noGeneratedScaffoldImports :: GeneratedScaffoldImportAuthority
noGeneratedScaffoldImports = GeneratedScaffoldImportAuthority [] [] [] []

permitsGeneratedScaffoldImport
  :: GeneratedScaffoldImportAuthority -> ModSummary -> (String,String)
  -> (PkgQual, Located ModuleName) -> Bool
permitsGeneratedScaffoldImport (GeneratedScaffoldImportAuthority scaffold _ _ _) summary requested (qualifier,imported) =
  qualifier == NoPkgQual && any
    (\(target,fingerprint,span',artifact) -> ms_mod summary == target && ms_hs_hash summary == fingerprint
      && requested == (exactUnit artifact,exactModule artifact)
      && sameImportOccurrenceSpan (getLoc imported) span') scaffold

sameImportOccurrenceSpan :: SrcSpan -> SrcSpan -> Bool
sameImportOccurrenceSpan left right = left == right && case (getBufSpan left,getBufSpan right) of
  (Strict.Just before,Strict.Just after) -> before == after
  _ -> False

readGeneratedScaffoldImportAuthority :: CapturedInterfaceInputs -> GeneratedScaffoldRecipe
  -> CapturedGeneratedImports -> DriverImportSyntax -> ModuleGraph -> HscEnv
  -> IO (Either String GeneratedScaffoldImportAuthority)
readGeneratedScaffoldImportAuthority (CapturedInterfaceInputs captured)
    recipe@(GeneratedScaffoldRecipe path target expected _ templateInterfaces templateGraph instanceScope purpose census)
    (CapturedGeneratedImports sourceBody@(CapturedGeneratedScaffoldSource capturedPath _ capturedCensus) _ syntax classified)
    driver sourceGraph env = do
  let parsed = driverParsedModule driver
  checked <- captureGeneratedScaffoldSource recipe path
  (sourceSha,fingerprint) <- case capturedResidentBody sourceBody of
    Just body -> pure (artifactSha256 body,fingerprintByteString (artifactBytes body))
    Nothing -> do
      (source,hash) <- sourceEvidenceWithFingerprint path
      pure (dependencySourceSha256 source,hash)
  targetPaths <- forM [summary | ModuleNode _ summary <- mgModSummaries' sourceGraph
      , moduleNameString (moduleName (ms_mod summary)) == target] $ \summary ->
    traverse (scaffoldPath purpose) (ml_hs_file (ms_location summary))
  supportInterface <- if purpose == CheckingCellTemplate
    then pure (Right Nothing)
    else fmap Just <$> resolveResumeInterface env
  pure $ do
    _ <- checked
    unless (capturedPath == path && capturedGeneratedScaffoldBytes sourceBody == expected && capturedCensus == census)
      (Left "generated scaffold imports belong to another captured source")
    unless (sourceSha == hexBytes (SHA256.hash expected))
      (Left "generated scaffold source changed during admission")
    -- This is DATA consistency, not request/attempt identity. The private
    -- pipeline transition supplies the driver matched to this whole capture.
    let signature occurrence = (importOccurrenceId occurrence,importOccurrenceDescriptor occurrence)
        occurrences = driverImportOccurrences driver
        capturedOccurrences = capturedImportOccurrences syntax
        identities = map importOccurrenceId capturedOccurrences
        origins = Map.fromList [(importOccurrenceId occurrence,origin)
          | CapturedGeneratedImportOccurrence occurrence origin <- classified]
        declarations = hsmodImports (unLoc (pm_parsed_source parsed))
    unless (map signature occurrences == map signature capturedOccurrences
        && map (\(CapturedGeneratedImportOccurrence occurrence _) -> signature occurrence) classified
          == map signature capturedOccurrences
        && length identities == Set.size (Set.fromList identities)
        && length declarations == length occurrences)
      (Left "generated scaffold driver lost its captured import occurrences")
    let protected = [(occurrence,unLoc located) | (occurrence,located) <- zip occurrences declarations
          , Map.lookup (importOccurrenceId occurrence) origins == Just ProtectedTemplate]
        -- The span is borrowed from this occurrence's actual driver AST. It
        -- never chooses a role or links raw and preprocessed source buffers.
        consumed summary predicate declaration = case
            [name | (qualifier,name) <- ms_textual_imps summary
              , predicate qualifier
              , unLoc name == unLoc (ideclName declaration)
              , sameImportOccurrenceSpan (getLoc name) (getLocA (ideclName declaration))] of
          [name] -> Right name
          _ -> Left "generated scaffold import lacks its exact consumed occurrence"
    summary <- case [summary | ModuleNode _ summary <- mgModSummaries' sourceGraph
        , moduleNameString (moduleName (ms_mod summary)) == target] of
      [summary] | ms_hs_hash summary == fingerprint && targetPaths == [Just path]
          && ms_mod summary == mkModule (stringToUnit (unitString (homeUnitId (hsc_home_unit env)))) (mkModuleName target)
          && ms_mod (pm_mod_summary parsed) == ms_mod summary
          && ms_hs_hash (pm_mod_summary parsed) == fingerprint -> Right summary
      _ -> Left "generated scaffold target summary differs from its protected source"
    support <- supportInterface
    forM_ support $ \iface -> do
      let owner = mi_module iface
          hiddenHomeWitnesses = filter (isHomeUnit (hsc_home_unit env) . moduleUnit)
            (dep_orphs (mi_deps iface) ++ dep_finsts (mi_deps iface))
      unless (null (mi_insts iface))
        (Left "generated scaffold support defines class instances")
      unless (null (mi_fam_insts iface))
        (Left "generated scaffold support defines family instances")
      unless (null hiddenHomeWitnesses)
        (Left "generated scaffold support imports home orphan or family witnesses")
      let exports = concatMap availNames (mi_exports iface)
      unless (all (\occurrence -> any (\name -> nameModule_maybe name == Just owner
          && occNameString (nameOccName name) == occurrence) exports) (if isTypedSegmentPurpose purpose
          then ["segmentPure", "segmentBind", "segmentFail", "settle", "resumeLifted"] else ["settle","resumeLifted"]))
        (Left "generated scaffold support has another export owner")
      declaration <- case [declaration | (_,declaration) <- protected
          , unLoc (ideclName declaration) == moduleName owner
          , ideclQualified declaration == QualifiedPre
          , fmap unLoc (ideclAs declaration) == Just (generatedScaffoldQualifier purpose)
          , ideclSource declaration == NotBoot && ideclImportList declaration == Nothing
          , case ideclPkgQual declaration of RawPkgQual package -> sl_fs package == fsLit "tidepool-resume"; _ -> False] of
        [declaration] -> Right declaration
        _ -> Left "generated scaffold package import lacks its protected occurrence"
      _ <- consumed summary (\qualifier -> case qualifier of
        OtherPkg package -> RealUnit (Definite package) == moduleUnit owner
        _ -> False) declaration
      pure ()
      -- This remains an ordinary external import. Package witnesses and the
      -- defining fat interface own its type and executable body evidence.
    templateNodes <- forM templateGraph $ \selected -> do
      let owner = (templateInterfaceUnit selected,templateInterfaceModule selected)
      (verified,_) <- maybe (Left "checked template graph interface is not retained") Right (Map.lookup owner captured)
      let (artifact,_) = verifiedExactInterface verified
      unless (exactSha256 artifact == templateInterfaceSha256 selected)
        (Left "checked template graph interface seal changed")
      pure (artifact,templateInterfaceImports selected)
    (reversedTemplateEdges,_) <- foldM (\(edges,remaining) (selected,_,expectedShape) -> do
      let owner = (templateInterfaceUnit selected,templateInterfaceModule selected)
          original = mkModule (stringToUnit (fst owner)) (mkModuleName (snd owner))
      unless (moduleUnit original == homeUnitAsUnit (hsc_home_unit env)
          && not (any (\case ModuleNode _ loaded -> ms_mod loaded == original; _ -> False)
            (mgModSummaries' sourceGraph)))
        (Left "checked template interface conflicts with current source")
      (verified,_) <- maybe (Left "checked template interface is not retained") Right
        (Map.lookup owner captured)
      let (artifact,iface) = verifiedExactInterface verified
      unless (exactSha256 artifact == templateInterfaceSha256 selected && mi_module iface == original)
        (Left "checked template interface seal changed")
      let matches (occurrence,declaration) =
            unLoc (ideclName declaration) == moduleName original
              && TemplateImportShape (importOccurrenceDescriptor occurrence) == expectedShape
              && ideclSource declaration == NotBoot
              && case ideclPkgQual declaration of NoRawPkgQual -> True; _ -> False
      (declaration,unclaimed) <- case break matches remaining of
        (before,(_,declaration):after) -> Right (declaration,before ++ after)
        _ -> Left "checked template interface lacks its protected structural occurrence"
      imported <- consumed summary (== NoPkgQual) declaration
      pure ((ms_mod summary,fingerprint,getLoc imported,artifact):edges,unclaimed))
      ([],protected) templateInterfaces
    let templateEdges = reverse reversedTemplateEdges
    orphanScopes <- case instanceScope of
      ImportedTemplateInstances -> pure []
      OriginalPreviewInstances (InterfacePreviewTarget owner) -> do
        (verified,_) <- maybe (Left "activation preview original target interface is not retained") Right
          (Map.lookup owner captured)
        let (_,iface) = verifiedExactInterface verified
        unless ((unitString (moduleUnit (mi_module iface)),moduleNameString (moduleName (mi_module iface))) == owner)
          (Left "activation preview original target interface owner changed")
        let orphans = Set.toAscList (Set.fromList
              ([mi_module iface | mi_orphan (mi_final_exts iface)] ++ dep_orphs (mi_deps iface)))
        forM_ (filter (isHomeUnit (hsc_home_unit env) . moduleUnit) orphans) $ \orphan ->
          unless ((unitString (moduleUnit orphan),moduleNameString (moduleName orphan))
              `Map.member` captured)
            (Left "activation preview original orphan interface is not retained")
        pure [OriginalPreviewOrphans (ms_mod summary) fingerprint orphans ImportedFamilies]
      OriginalPreviewInstances (PrivatePreviewTarget owner _ imports orphans families) -> do
        let asModule (unit,name) = mkModule (stringToUnit unit) (mkModuleName name)
        when (Map.member owner captured || any (\case
            ModuleNode _ loaded -> ms_mod loaded == asModule owner
            _ -> False) (mgModSummaries' sourceGraph))
          (Left "activation preview private target conflicts with a captured or current module")
        -- A Join can name a hidden defining module in its sealed dependencies.
        -- Such a witness must still resolve in the exact captures. Do not make
        -- it a lexical root or accept an unrelated captured sibling.
        imported <- forM imports $ \key -> do
          (verified,_) <- maybe (Left "activation preview private import is not retained") Right
            (Map.lookup key captured)
          pure (snd (verifiedExactInterface verified))
        let witnessed dependencies defines = Set.fromList (concat
              [ [mi_module iface | defines iface] ++ dependencies (mi_deps iface) | iface <- imported ])
            requireHome allowed keys = forM_ keys $ \key ->
              when (fst key == "main") $
                unless (Map.member key captured && Set.member (asModule key) allowed)
                  (Left "activation preview private HOME witness lacks a consumed interface")
        requireHome (witnessed dep_orphs (mi_orphan . mi_final_exts)) orphans
        requireHome (witnessed dep_finsts (not . null . mi_fam_insts)) families
        pure [OriginalPreviewOrphans (ms_mod summary) fingerprint (map asModule orphans)
          (PrivateFamilies (map asModule families))]
    let instanceEdges = case instanceScope of
          ImportedTemplateInstances -> []
          OriginalPreviewInstances _ -> [(ms_mod summary,fingerprint,
            [(exactUnit artifact,exactModule artifact) | (artifact,_) <- templateNodes])]
    pure (GeneratedScaffoldImportAuthority templateEdges templateNodes instanceEdges orphanScopes)

readCheckedValueImportAuthority
  :: HscEnv -> [ExactIfaceArtifact] -> IO (Either String CheckedValueImportAuthority)
readCheckedValueImportAuthority env artifacts
  | any (not . checkedValueOwner) artifacts = pure (Left "checked value import has another owner")
  | otherwise = do
      verified <- readVerifiedExactIfaceClosure env artifacts
      pure (verified >>= (`checkedValueImportAuthorityFromVerified` artifacts))

-- | Allocate resolution cells independently of every retained context.
-- The worker owns interpreter transitions. Even unloading an empty set
-- initializes GHC's loader and can start a new process on a retired capture.
freshExactContext :: HscEnv -> IO HscEnv
freshExactContext env = do
  timing <- readTimingEnabled
  timeDetailPhase timing "exact_scope" "fresh_state" $ do
    eps <- initExternalUnitCache
    finder <- initFinderCache
    let cleared = discardIC (withoutPreviewOrphanPlugin env)
        units = hsc_unit_env cleared
        homes = fmap (\home -> home { homeUnitEnv_hpt = emptyHomePackageTable })
          (ue_home_unit_graph units)
    pure cleared
      { hsc_FC = finder
      , hsc_package_base = Nothing
      , hsc_targets = []
      , hsc_mod_graph = mkModuleGraph []
      , hsc_type_env_vars = emptyKnotVars
      , hsc_unit_env = units { ue_eps = eps, ue_home_unit_graph = homes }
      }

-- One compiler universe owns package locations, including unsuccessful searches.
-- This cache is independent of every attempt's finder, so a miss never walks
-- completed environments. Its home inventory cannot become package authority.
data PackageFinderFacts = PackageFinderFacts
  !UnitId !Ways !NameCacheIdentity !(IORef ExternalPackageState) !FinderCache

-- GHC's installed lookup chooses interface suffixes from these ways. Its
-- cache key contains only the module and boot bit. RTS-only ways never
-- change the interface and remain valid per-file options.
packageInterfaceWays :: DynFlags -> Ways
packageInterfaceWays = fullWays . ways

newPackageFinderFacts :: HscEnv -> IO PackageFinderFacts
newPackageFinderFacts env = do
  (home,profile) <- requirePackageHome env
  let owner = euc_eps (ue_eps (hsc_unit_env env))
      homeModule (m,_) = toUnitId (moduleUnit m) == home
  external <- readIORef owner
  when (any homeModule (moduleEnvToList (eps_PIT external))) $
    throwIO ExactContextContainsHomePackageInterface
  -- Keep the package owner shared even when two import closures disagree.
  -- GHC retains all equations for lookup by module and installs the selected
  -- orphan equations in each importer's local typechecking environment.
  atomicModifyIORef' owner (\eps -> (scopePackageFamilies eps, ()))
  issuer <- captureNameCacheIdentity (hsc_NC env)
  PackageFinderFacts home profile issuer owner <$> packageLocationCache (hsc_dflags env)

-- GHC constructs package locations with lazy object and HIE output paths
-- from the importing task's flags. Share only the exact installed inputs.
-- Project package output coordinates under the installed path using the
-- boot suffixes, without keeping either task settings or scratch paths.
packageLocationCache :: DynFlags -> IO FinderCache
packageLocationCache flags = do
  cache <- initFinderCache
  let options = initFinderOpts flags
      !object = finder_objectSuf options
      !dynamic = finder_dynObjectSuf options
      !hie = finder_hieSuf options
      detach result = case result of
        InstalledFound location owner
          -- GHC.Prim has no on-disk location, including no interface.
          | installedModuleEq owner gHC_PRIM -> pure result
          | otherwise -> do
              hi <- evaluate (ml_hi_file_ospath location)
              dynHi <- evaluate (ml_dyn_hi_file_ospath location)
              let stored = OsPathModLocation Nothing hi dynHi
                    (OsPath.replaceExtension hi object) (OsPath.replaceExtension hi dynamic)
                    (OsPath.replaceExtension hi hie)
              pure (InstalledFound stored owner)
        -- GHC projects paths lazily from pairs containing whole locations.
        InstalledNotFound paths unit -> do
          mapM_ evaluate paths
          mapM_ evaluate unit
          pure result
        InstalledNoPackage unit -> evaluate unit >> pure result
  pure cache {addToFinderCache = \key value ->
    detach value >>= addToFinderCache cache key}

-- Standalone callers have no retained universe and share no finder facts.
forkExactContext :: HscEnv -> IO HscEnv
forkExactContext env = do
  packages <- newPackageFinderFacts env
  forkExactContextWithPackageFacts packages env

data ExactContextForkFailure
  = ExactContextRequiresCompilationManager
  | ExactContextRequiresSingleDefiniteHomeUnit
  | ExactContextContainsHomePackageInterface
  | ExactContextPackageOwnerMismatch
  | ExactContextPackageWaysMismatch
  | ExactContextContainsForeignHome Module
  | ExactContextMissingHomeDependency Module Module
  deriving Eq

instance Show ExactContextForkFailure where
  show ExactContextRequiresCompilationManager = "exact context requires the compilation manager"
  show ExactContextRequiresSingleDefiniteHomeUnit = "exact context requires one definite HOME unit"
  show ExactContextPackageOwnerMismatch = "exact context belongs to a different compiler universe"
  show ExactContextPackageWaysMismatch = "exact context requires matching package interface ways"
  show ExactContextContainsHomePackageInterface = "exact context contains a HOME package interface"
  show (ExactContextContainsForeignHome owner) =
    "exact context contains foreign HOME module " ++ exactModuleLabel owner
  show (ExactContextMissingHomeDependency owner dependency) =
    "exact context HOME module " ++ exactModuleLabel owner
      ++ " is missing dependency " ++ exactModuleLabel dependency

exactModuleLabel :: Module -> String
exactModuleLabel owner = unitString (moduleUnit owner) ++ ":" ++ moduleNameString (moduleName owner)

instance Exception ExactContextForkFailure

requirePackageHome :: HscEnv -> IO (UnitId,Ways)
requirePackageHome env = do
  unless (ghcMode (hsc_dflags env) == CompManager) $
    throwIO ExactContextRequiresCompilationManager
  let active = ue_current_unit (hsc_unit_env env)
  -- hsc_home_unit_maybe requires the active HUG entry to exist.
  unless (hsc_all_home_unit_ids env == Set.singleton active) $
    throwIO ExactContextRequiresSingleDefiniteHomeUnit
  case hsc_home_unit_maybe env of
    Just home | isHomeUnitDefinite home && homeUnitId home == active -> do
      -- Make restores the HOME flags when switching the active unit.
      let restored = homeUnitEnv_dflags (ue_currentHomeUnitEnv (hsc_unit_env env))
          profile = packageInterfaceWays (hsc_dflags env)
      unless (ghcMode restored == CompManager) $
        throwIO ExactContextRequiresCompilationManager
      unless (packageInterfaceWays restored == profile) $
        throwIO ExactContextPackageWaysMismatch
      pure (active,profile)
    _ -> throwIO ExactContextRequiresSingleDefiniteHomeUnit

-- Lazy HMI details capture their original HscEnv. Copying its EPS cell would
-- let those details load package declarations/instances into the old cell,
-- leaving the selected attempt with types but without their instances. Keep
-- that package owner for the fixed compiler universe; HPT, home locations and
-- file hashes still belong to the selected attempt.
--
-- The pinned CompManager keeps both successful and missing HOME lookups
-- out of EPS. Check its initial contents once, then require the same owner
-- on every fork. A fork cannot repair an already-running sibling's lookup.
forkExactContextWithPackageFacts :: PackageFinderFacts -> HscEnv -> IO HscEnv
forkExactContextWithPackageFacts (PackageFinderFacts packageHome issued names packageOwner packages) env = do
  (home,profile) <- requirePackageHome env
  unless (home == packageHome && euc_eps (ue_eps (hsc_unit_env env)) == packageOwner
      && nameCacheIdentity (hsc_NC env) == names) $
    throwIO ExactContextPackageOwnerMismatch
  unless (profile == issued) $
    throwIO ExactContextPackageWaysMismatch
  localFinder <- initFinderCache
  let selected :: InstalledModuleWithIsBoot -> FinderCache
      selected (GWIB owner _)
        | moduleUnit owner == home = localFinder
        | otherwise = packages
      finder = localFinder
        { lookupFinderCache = \key -> lookupFinderCache (selected key) key
        , addToFinderCache = \key -> addToFinderCache (selected key) key
        }
  pure (discardIC (withoutPreviewOrphanPlugin env))
    { hsc_FC = finder, hsc_targets = [], hsc_type_env_vars = emptyKnotVars
    }

-- Direct, orphan and family dependencies may contribute instances even
-- when the declaration has no recorded use of an exported identifier.
homeInterfaceDependencies :: HscEnv -> ModIface -> Set.Set Module
homeInterfaceDependencies env iface = Set.filter (isHomeUnit (hsc_home_unit env) . moduleUnit) $ Set.fromList $
  [mkModule (stringToUnit unit) (mkModuleName name)
  | (unit,name) <- homeInterfaceUsageOwners env iface]
  ++ [mkModule (stringToUnit (unitIdString unit)) (gwib_mod name)
     | (unit,name) <- Set.toList (dep_direct_mods (mi_deps iface))]
  ++ dep_orphs (mi_deps iface) ++ dep_finsts (mi_deps iface)

-- The ordinary source subset of a lexical facade can be tied independently
-- only if its exact requirements and GHC's actual HOME dependencies close.
-- A mixed knot stays on the request-local path.
hydrateClosedSourceHomes :: PackageFinderFacts -> HscEnv -> [VerifiedExactInterface]
  -> IO (Maybe HydratedInterfaceClosure)
hydrateClosedSourceHomes packages boot selected
  | null selected || not (null (eltsHpt (hsc_HPT boot)))
    || not (null (mgModSummaries' (hsc_mod_graph boot))) || not (all closed selected) = pure Nothing
  | otherwise = case capturedInterfaceInputs selected of
      Left InterfaceInputDependenciesMissing{} -> pure Nothing
      Left failure -> throwIO failure
      Right inputs -> do
        clean <- forkExactContextWithPackageFacts packages boot
        Just . hydratedExactInputs <$> hydrateInterfaceInputs clean inputs
  where
    owners = Set.fromList [mi_module (snd (verifiedExactInterface value)) | value <- selected]
    closed (VerifiedExactInterface _ (DecodedTypeInterface iface) _ _) =
      mi_hsc_src iface == HsSrcFile && isHomeUnit (hsc_home_unit boot) (moduleUnit (mi_module iface))
        && homeInterfaceDependencies boot iface `Set.isSubsetOf` owners
    closed _ = False

-- Completed HOME details retain their original HPT knot. They need no HOME
-- filesystem fallback in CompManager, but every recorded HOME dependency must
-- remain in that table. Publish no request-local Finder or source graph.
retainClosedHomeContext :: PackageFinderFacts -> Maybe Module -> HscEnv -> IO HscEnv
retainClosedHomeContext packages excluded env = do
  retained <- forkExactContextWithPackageFacts packages env
  let active = homeUnitAsUnit (hsc_home_unit retained)
      roots = Set.toAscList (Set.fromList
        [mi_module (hm_iface home) | home <- eltsHpt (hsc_HPT retained)
          , Just (mi_module (hm_iface home)) /= excluded])
      close seen [] = pure seen
      close seen ((issuer,owner):pending)
        | owner `Set.member` seen = close seen pending
        | otherwise = do
            unless (moduleUnit owner == active) (throwIO (ExactContextContainsForeignHome owner))
            home <- case lookupHpt (hsc_HPT retained) (moduleName owner) of
              Just selected | mi_module (hm_iface selected) == owner -> pure selected
              _ -> throwIO (ExactContextMissingHomeDependency issuer owner)
            let dependencies = Set.toAscList (homeInterfaceDependencies retained (hm_iface home))
            close (Set.insert owner seen) ([(owner,dependency) | dependency <- dependencies] ++ pending)
  selected <- close Set.empty [(owner,owner) | owner <- roots]
  pure (hscUpdateHPT (filterHpt ((`Set.member` selected) . mi_module . hm_iface)) retained)
    {hsc_mod_graph=mkModuleGraph [],hsc_targets=[],hsc_type_env_vars=emptyKnotVars}

-- Reading every interface before installing any of them prevents a corrupt
-- member of an implementation SCC from partially mutating the HPT.
readExactIfaceArtifacts
  :: HscEnv -> [ExactIfaceArtifact] -> IO (Either String [(ExactIfaceArtifact, ModIface)])
readExactIfaceArtifacts = readExactIfaceArtifactsWith (BS.readFile . exactPath)

readExactIfaceArtifactsWith :: (ExactIfaceArtifact -> IO BS.ByteString)
  -> HscEnv -> [ExactIfaceArtifact] -> IO (Either String [(ExactIfaceArtifact, ModIface)])
readExactIfaceArtifactsWith readInput = readExactIfaceArtifactsUsing (readOneWith readInput)

readExactIfaceArtifactsUsing :: (HscEnv -> ExactIfaceArtifact -> IO (Either String value))
  -> HscEnv -> [ExactIfaceArtifact] -> IO (Either String [value])
readExactIfaceArtifactsUsing readInterface env artifacts
  | Set.size moduleNames /= length artifacts = pure (Left "duplicate exact interface owner")
  | any (\artifact -> length (exactSha256 artifact) /= 64
      || not (all isHexDigit (exactSha256 artifact))) artifacts =
      pure (Left "invalid exact interface digest")
  | any (\artifact -> any (`Set.notMember` owners) (exactRequirements artifact)) artifacts =
      pure (Left "incomplete exact interface dependency closure")
  | otherwise = do
      timing <- readTimingEnabled
      timeDetailPhase timing "exact_scope" "verify_interfaces" $
        sequence <$> forM artifacts (readInterface env)
  where
    moduleNames = Set.fromList (map exactModule artifacts)
    owners = Set.fromList [(exactUnit artifact, exactModule artifact) | artifact <- artifacts]

-- A physical request owns lazy decoded interfaces separately from encoded
-- custody. ModIface retains Names but no HscEnv or captured-file path. Sharing
-- is valid only for the actual NameCache that issued those Names; a fresh cache
-- decodes independently even when every input digest is identical.
data RequestIfaceDecoder = RequestIfaceDecoder !(Maybe RequestIfaceDecoder)
  !(MVar (IfaceRetention,[(NameCacheIdentity,IfaceDecodes)]))

type IfaceDecodes = Map.Map (String,String,String) (Shared.Entry (Either String ModIface))

data IfaceRetention = UnrestrictedIfaceRetention | RetainedIfaceSeals (Set.Set String)

instance Show RequestIfaceDecoder where show _ = "RequestIfaceDecoder"

newRequestIfaceDecoder :: IO RequestIfaceDecoder
newRequestIfaceDecoder = RequestIfaceDecoder Nothing <$> newMVar (UnrestrictedIfaceRetention,[])

-- An admission may borrow an existing decode or demand a new one. The parent
-- still owns its retention policy. Only the admission keeps every live decode
-- across the independent selections made by its stages and retries.
newAdmissionIfaceDecoder :: RequestIfaceDecoder -> IO RequestIfaceDecoder
newAdmissionIfaceDecoder parent = RequestIfaceDecoder (Just parent) <$> newMVar (UnrestrictedIfaceRetention,[])

pruneRequestIfaceDecoder :: Set.Set String -> RequestIfaceDecoder -> IO Int
pruneRequestIfaceDecoder selected (RequestIfaceDecoder _ state) = modifyMVarMasked state $ \(_,universes) -> do
  let retained = [(cache,chosen) | (cache,facts) <- universes
        , let chosen = Map.filterWithKey (\(_,_,sha) entry ->
                      Shared.loadingEntry entry || sha `Set.member` selected) facts
        , not (Map.null chosen)]
  -- Decoding follows scope acquisition. Later readers may use live captured
  -- inputs without reintroducing facts already excluded from inactive retention.
  -- Outstanding readers keep their election through pruning. A loader
  -- finishing after pruning will check the new policy before publication.
  count <- evaluate (sum [Map.foldl' (\n entry -> if Shared.loadingEntry entry then n else n + 1) 0 facts
    | (_,facts) <- retained])
  _ <- evaluate (Set.size selected)
  pure ((RetainedIfaceSeals selected,retained),count)

readCapturedExactIfaceArtifacts :: RequestIfaceDecoder -> (ExactIfaceArtifact -> IO ArtifactBytes)
  -> HscEnv -> [ExactIfaceArtifact] -> IO (Either String [(ExactIfaceArtifact,ModIface)])
readCapturedExactIfaceArtifacts decoder readInput = readExactIfaceArtifactsUsing (readCapturedOne decoder readInput)

readCapturedExactIfaceClosureWithCheckedValues :: RequestIfaceDecoder -> (ExactIfaceArtifact -> IO ArtifactBytes)
  -> HscEnv -> [ExactIfaceArtifact] -> [ExactIfaceArtifact] -> IO (Either String CapturedInterfaceInputs)
readCapturedExactIfaceClosureWithCheckedValues decoder readInput =
  readVerifiedExactIfaceClosureWithCheckedValuesUsing (readCapturedVerifiedOne decoder readInput)

readCapturedOne :: RequestIfaceDecoder -> (ExactIfaceArtifact -> IO ArtifactBytes)
  -> HscEnv -> ExactIfaceArtifact -> IO (Either String (ExactIfaceArtifact,ModIface))
readCapturedOne decoder readInput env artifact =
  fmap verifiedExactInterface <$> readCapturedVerifiedOne decoder readInput env artifact

readCapturedVerifiedOne :: RequestIfaceDecoder -> (ExactIfaceArtifact -> IO ArtifactBytes)
  -> HscEnv -> ExactIfaceArtifact -> IO (Either String VerifiedExactInterface)
readCapturedVerifiedOne decoder readInput env artifact = do
  -- Every consumer supplies its own alias and token, including on reuse.
  -- Only the raw decode crosses roles. Checked values and completed homes
  -- acquire their own package proofs and allocation ownership downstream.
  token <- readInput artifact
  unless (artifactSha256 token == exactSha256 artifact) (fail "captured interface token differs from requested seal")
  decoded <- decode token decoder
  pure ((\iface -> VerifiedExactInterface artifact (DecodedTypeInterface iface) token cache) <$> decoded)
  where
    !cache = nameCacheIdentity (hsc_NC env)
    key = (exactUnit artifact,exactModule artifact,exactSha256 artifact)
    select (_,universes) = maybe Map.empty id (lookup cache universes)
    replace entries (retention,universes) =
      let rest = filter ((/= cache) . fst) universes
          next = if Map.null entries then rest else (cache,entries) : rest
      in length rest `seq` next `seq` (retention,next)
    retain _ (Left _) = False
    retain (UnrestrictedIfaceRetention,_) _ = True
    retain (RetainedIfaceSeals selected,_) _ = exactSha256 artifact `Set.member` selected
    decode token (RequestIfaceDecoder parent state) = do
      (hit,result) <- Shared.lookupSharedLoad state select replace retain key $ case parent of
        Just retained -> decode token retained
        Nothing -> do
          verified <- readVerifiedOneTokenWith (const (pure token)) env artifact
          case verified of
            Left failure -> pure (Left failure)
            Right value -> do
              iface <- evaluate (snd (verifiedExactInterface value))
              pure (Right iface)
      when hit $ do
        timing <- readTimingEnabled
        emitCount timing ("exact_iface_decode_reuse." ++ exactModule artifact) 1
      pure result

readOneWith :: (ExactIfaceArtifact -> IO BS.ByteString) -> HscEnv -> ExactIfaceArtifact
  -> IO (Either String (ExactIfaceArtifact, ModIface))
readOneWith readInput env artifact = fmap verifiedExactInterface <$> readVerifiedOneWith readInput env artifact

readVerifiedOneWith :: (ExactIfaceArtifact -> IO BS.ByteString) -> HscEnv -> ExactIfaceArtifact
  -> IO (Either String VerifiedExactInterface)
readVerifiedOneWith readInput = readVerifiedOneTokenWith (fmap captureArtifactBytes . readInput)

readVerifiedOneTokenWith :: (ExactIfaceArtifact -> IO ArtifactBytes) -> HscEnv -> ExactIfaceArtifact
  -> IO (Either String VerifiedExactInterface)
readVerifiedOneTokenWith readInput env artifact = do
  timing <- readTimingEnabled
  emitCount timing ("exact_iface_read_calls." ++ exactModule artifact) 1
  readResult <- try (readInput artifact) :: IO (Either IOException ArtifactBytes)
  case readResult of
    Left _ -> pure (Left ("interface unavailable: " ++ exactModule artifact))
    Right body -> do
      emitCount timing ("exact_iface_read_bytes." ++ exactModule artifact) (fromIntegral (BS.length (artifactBytes body)))
      readVerified timing body
  where
   readVerified timing body =
    if artifactSha256 body /= map toLower (exactSha256 artifact)
    then pure (Left ("interface digest mismatch: " ++ exactModule artifact))
    else do
      -- Decode the exact bytes that passed the digest check. Reading the
      -- candidate path again would admit a different interface between the
      -- hash and GHC's decoder, even if a later revalidation observed the
      -- original bytes restored.
      let owner = mkModule (stringToUnit (exactUnit artifact))
            (mkModuleName (exactModule artifact))
      issuer <- captureNameCacheIdentity (hsc_NC env)
      decoded <- try @SomeException (withCapturedIface timing (exactModule artifact) (artifactBytes body) $ \path -> do
        emitCount timing ("exact_iface_decode_reads." ++ exactModule artifact) 1
        readIface (hsc_dflags env) (hsc_NC env) owner path)
      case decoded of
        Left failure -> case fromException failure :: Maybe SomeAsyncException of
          Just async -> throwIO async
          Nothing -> pure (Left ("interface read failed: " ++ exactModule artifact))
        Right result -> pure $ case result of
          MErr.Failed _ -> Left ("interface read failed: " ++ exactModule artifact)
          MErr.Succeeded iface
            | unitString (moduleUnit (mi_module iface)) /= exactUnit artifact
                || moduleNameString (moduleName (mi_module iface)) /= exactModule artifact ->
                Left ("interface owner mismatch: " ++ exactModule artifact)
            | isJust (mi_extra_decls iface) ->
                Left ("interface contains defining Core: " ++ exactModule artifact)
            | otherwise -> Right (VerifiedExactInterface artifact (DecodedTypeInterface iface) body issuer)

data OriginalInterfaceCaptureFailure
  = OriginalInterfaceChanged String String
  | ConflictingOriginalInterfaces
  | FinalizedOriginalConflict String String
  deriving Show

instance Exception OriginalInterfaceCaptureFailure

-- Original product publication and type witnesses share the same serializer
-- and immutable bytes. This cache belongs only to the completed transaction;
-- it neither consults source nor survives in a worker-global map.
data OriginalInterfaceArtifacts = OriginalInterfaceArtifacts
  HscEnv (Map.Map Module FinalizedModule) (Map.Map Module (Maybe ExactIfaceArtifact,ArtifactBytes)) [OriginalSessionInterface] FilePath
  (IORef (Map.Map Module (Maybe ArtifactBytes)))
  (Module -> Maybe (ExactIfaceArtifact,ArtifactBytes))

data SessionCaptureOrigin = ImportedSessionCapture | ProducedSessionCapture
  deriving Eq

data OriginalSessionInterface = OriginalSessionInterface SessionCaptureOrigin CapturedSessionInterface

-- Only finalization products and explicit admitted captures can supply a home
-- owner. A checking HPT entry is provisional and cannot issue original bytes.
newOriginalInterfaceArtifacts :: HscEnv -> Map.Map ModuleName FinalizedModule
  -> [ExactIfaceArtifact] -> FilePath -> IO OriginalInterfaceArtifacts
newOriginalInterfaceArtifacts env finalized retained =
  newOriginalInterfaceArtifactsWithSessionCaptures env finalized retained []

-- | Hydrated session snapshots supply type-dependency seals alongside exact
-- captures, including compiler-produced typed outputs. They do not enter the
-- finalized-source or executable inventory or authorize live values.
newOriginalInterfaceArtifactsWithSessionCaptures :: HscEnv -> Map.Map ModuleName FinalizedModule
  -> [ExactIfaceArtifact] -> [CapturedSessionInterface] -> FilePath -> IO OriginalInterfaceArtifacts
newOriginalInterfaceArtifactsWithSessionCaptures env finalized retained injected =
  newOriginalInterfaceArtifactsWithSessionOutputs env finalized retained injected []

newOriginalInterfaceArtifactsWithSessionOutputs :: HscEnv -> Map.Map ModuleName FinalizedModule
  -> [ExactIfaceArtifact] -> [CapturedSessionInterface] -> [CapturedSessionInterface]
  -> FilePath -> IO OriginalInterfaceArtifacts
newOriginalInterfaceArtifactsWithSessionOutputs = newOriginalInterfaceArtifactsWithReader (fmap captureArtifactBytes . BS.readFile . exactPath)

newOriginalInterfaceArtifactsWithReader :: (ExactIfaceArtifact -> IO ArtifactBytes)
  -> HscEnv -> Map.Map ModuleName FinalizedModule
  -> [ExactIfaceArtifact] -> [CapturedSessionInterface] -> [CapturedSessionInterface]
  -> FilePath -> IO OriginalInterfaceArtifacts
newOriginalInterfaceArtifactsWithReader readInput =
  newOriginalInterfaceArtifactsWithLookup readInput (const Nothing)

newOriginalInterfaceArtifactsWithLookup :: (ExactIfaceArtifact -> IO ArtifactBytes)
  -> (Module -> Maybe (ExactIfaceArtifact,ArtifactBytes))
  -> HscEnv -> Map.Map ModuleName FinalizedModule
  -> [ExactIfaceArtifact] -> [CapturedSessionInterface] -> [CapturedSessionInterface]
  -> FilePath -> IO OriginalInterfaceArtifacts
newOriginalInterfaceArtifactsWithLookup readInput borrow env finalized retained injected produced directory = do
  captures <- forM retained $ \artifact -> do
    body <- readInput artifact
    unless (artifactSha256 body == exactSha256 artifact) $
      throwIO (OriginalInterfaceChanged (exactUnit artifact) (exactModule artifact))
    let owner = mkModule (stringToUnit (exactUnit artifact)) (mkModuleName (exactModule artifact))
    pure (owner, (Just artifact,body))
  let originals = Map.fromList
        [(mi_module (hm_iface (finalizedHomeModInfo original)), original)
        | original <- Map.elems finalized]
      snapshotsWithOrigin = [(ImportedSessionCapture,snapshot) | snapshot <- injected]
        ++ [(ProducedSessionCapture,snapshot) | snapshot <- produced]
      selected = captures ++ [(owner,(Nothing,body)) | (_,snapshot) <- snapshotsWithOrigin
        , let (owner,body) = capturedSessionInterfaceBody snapshot]
      preserveDescriptor new@(Just _,_) _ = new
      preserveDescriptor _ old = old
      admitted = Map.fromListWith preserveDescriptor selected
      matches (owner,(descriptor,body)) = case Map.lookup owner admitted of
        Just (actual,bytes) -> bytes == body && case (descriptor,actual) of
          (Just requested,Just issued) -> sameExactInterfaceIdentity requested issued
          (Just _,Nothing) -> False
          _ -> True
        Nothing -> False
  unless (all matches selected) $
    throwIO ConflictingOriginalInterfaces
  let snapshots = Map.fromList [(owner,(origin,snapshot)) | (origin,snapshot) <- snapshotsWithOrigin
        , let (owner,_) = capturedSessionInterface snapshot]
  unless (all (\(origin,snapshot) -> let (owner,bytes) = capturedSessionInterface snapshot
          in case Map.lookup owner snapshots of
            Just (selectedOrigin,selectedSnapshot) -> selectedOrigin == origin
              && sameCapturedSessionInterfaceOwner selectedSnapshot snapshot
              && capturedSessionInterface selectedSnapshot == (owner,bytes)
              && capturedSessionInterfaceEvidence selectedSnapshot == capturedSessionInterfaceEvidence snapshot
            Nothing -> False) snapshotsWithOrigin) $ throwIO ConflictingOriginalInterfaces
  let paired = [OriginalSessionInterface origin snapshot | (origin,snapshot) <- Map.elems snapshots]
  captured <- newIORef Map.empty
  pure (OriginalInterfaceArtifacts env originals admitted paired directory captured borrow)

originalSessionInterfaces :: OriginalInterfaceArtifacts -> [CapturedSessionInterface]
originalSessionInterfaces (OriginalInterfaceArtifacts _ _ _ selected _ _ _) =
  [snapshot | OriginalSessionInterface ImportedSessionCapture snapshot <- selected]

originalProducedSessionInterfaces :: OriginalInterfaceArtifacts -> [CapturedSessionInterface]
originalProducedSessionInterfaces (OriginalInterfaceArtifacts _ _ _ selected _ _ _) =
  [snapshot | OriginalSessionInterface ProducedSessionCapture snapshot <- selected]

originalInterfaceBytes :: OriginalInterfaceArtifacts -> Module -> IO (Maybe BS.ByteString)
originalInterfaceBytes artifacts owner = fmap artifactBytes <$> originalInterfaceBody artifacts owner

originalInterfaceSha256 :: OriginalInterfaceArtifacts -> Module -> IO (Maybe String)
originalInterfaceSha256 artifacts owner = fmap artifactSha256 <$> originalInterfaceBody artifacts owner

originalRetainedInterface :: OriginalInterfaceArtifacts -> Module -> Maybe (ExactIfaceArtifact,ArtifactBytes)
originalRetainedInterface (OriginalInterfaceArtifacts _ _ retained _ _ _ borrow) owner =
  case Map.lookup owner retained of
    Just (Just artifact,body) -> Just (artifact,body)
    Just _ -> Nothing
    Nothing -> borrow owner

-- Explicit admitted input captures keep their original descriptor and bytes.
-- Provisional HPT homes and descriptor-less session snapshots are excluded.
originalRetainedInterfaceCaptures :: OriginalInterfaceArtifacts
  -> Map.Map (String,String) (ExactIfaceArtifact,ArtifactBytes)
originalRetainedInterfaceCaptures (OriginalInterfaceArtifacts _ _ retained _ _ _ _) = Map.fromList
  [((exactUnit artifact,exactModule artifact),(artifact,body))
  | (Just artifact,body) <- Map.elems retained]

originalInterfaceBody :: OriginalInterfaceArtifacts -> Module
  -> IO (Maybe ArtifactBytes)
originalInterfaceBody (OriginalInterfaceArtifacts env originals retained _ directory captured borrow) owner = do
  known <- Map.lookup owner <$> readIORef captured
  case known of
    Just artifact -> pure artifact
    Nothing -> do
      external <- hscEPS env
      let matches interface = if mi_module interface == owner then Just interface else Nothing
          productInterface = Map.lookup owner originals >>= matches . hm_iface . finalizedHomeModInfo
          packageInterface = lookupModuleEnv (eps_PIT external) owner >>= matches
      retainedBody <- case Map.lookup owner retained of
        Just (_,bytes) -> pure (Just bytes)
        Nothing -> case borrow owner of
          Nothing -> pure Nothing
          Just (descriptor,bytes) -> do
            unless (exactUnit descriptor == unitString (moduleUnit owner)
                && exactModule descriptor == moduleNameString (moduleName owner)
                && exactSha256 descriptor == artifactSha256 bytes) $
              throwIO (OriginalInterfaceChanged (unitString (moduleUnit owner))
                (moduleNameString (moduleName owner)))
            pure (Just bytes)
      artifact <- case productInterface of
        Just _ -> do
          original <- maybe (fail "finalized interface has no semantic owner") pure (Map.lookup owner originals)
          finalized <- Just <$> captureFinalizedInterface original
          case (retainedBody, finalized) of
            (Just admitted, Just bytes) | admitted /= bytes ->
              throwIO (FinalizedOriginalConflict (unitString (moduleUnit owner)) (moduleNameString (moduleName owner)))
            _ -> pure finalized
        Nothing -> case retainedBody of
          Just bytes -> pure (Just bytes)
          Nothing | toUnitId (moduleUnit owner) `Set.member` hsc_all_home_unit_ids env -> pure Nothing
          Nothing -> packageArtifact packageInterface
      modifyIORef' captured (Map.insert owner artifact)
      pure artifact
  where
    seal bytes = Just (captureArtifactBytes bytes)
    serialize interface = seal <$> serializeOriginalInterface env directory interface
    sameOriginal selected actual = mi_module actual == owner
      && mi_iface_hash (mi_final_exts actual) == mi_iface_hash (mi_final_exts selected)
    packageArtifact selected = do
      -- Resolving a wired-in Name can supply its TyThing without loading its
      -- interface. Sealing still requires the original package interface;
      -- load it through the pinned module environment before capturing bytes.
      admitted <- case selected of
        Just interface -> pure (Just interface)
        Nothing -> initIfaceLoad env
          (loadInterface (text "original type witness interface") owner ImportBySystem)
          >>= \loaded -> pure $ case loaded of
            MErr.Succeeded interface | mi_module interface == owner -> Just interface
            MErr.Succeeded _ -> Nothing
            MErr.Failed _ -> Nothing
      case admitted of
        Nothing -> pure Nothing
        Just original -> do
          full <- readPackageInterface env owner
          case full of
            Right (interface, location)
              | mi_module interface == owner
              , sameOriginal original interface ->
                  if owner == gHC_PRIM then serialize interface else do
                    -- EPS interfaces contain panic-elided declarations. Read
                    -- the installed artifact through the original owner and
                    -- decode the same captured bytes before sealing them.
                    capturedBytes <- try @IOException (BS.readFile (ml_hi_file location))
                    case capturedBytes of
                      Left _ -> pure Nothing
                      Right bytes -> do
                        decoded <- withCapturedIface False (moduleNameString (moduleName owner)) bytes $
                          readIface (hsc_dflags env) (hsc_NC env) owner
                        pure $ case decoded of
                          MErr.Succeeded original
                            | sameOriginal interface original -> seal bytes
                          _ -> Nothing
            _ -> pure Nothing

-- GHC's home-interface knot allows mutually recursive source/boot modules to
-- resolve each other's original Names while typechecking their details.
hydrateExactScope
  :: HscEnv -> [(ExactIfaceArtifact, ModIface)] -> IO HscEnv
hydrateExactScope env loaded = do
  forM_ loaded $ \(artifact, iface) -> do
    let owner = mi_module iface
    unless (owner == mkModule (stringToUnit (exactUnit artifact))
        (mkModuleName (exactModule artifact))) $
      fail "exact hydration interface owner differs from its selected artifact"
  hydrateOriginalInterfaces env (map snd loaded)

-- A hydrated closure carries actual compiler allocations without retaining HscEnv.
data HydratedCompilerInterface = OwnedHomeInterface !CompletedInterfaceOwner
  | UnownedThinHomeInterface !HomeModInfo

data VerifiedHydratedInterface = VerifiedHydratedInterface !ExactIfaceArtifact
  !HydratedCompilerInterface !ArtifactBytes !NameCacheIdentity

newtype HydratedInterfaceClosure = HydratedInterfaceClosure
  (Map.Map (String,String) (VerifiedHydratedInterface,[ExactIfaceArtifact]))

emptyHydratedInterfaceClosure :: HydratedInterfaceClosure
emptyHydratedInterfaceClosure = HydratedInterfaceClosure Map.empty

-- Non-authorizing selection may inspect a thin interface, but cannot issue a
-- completed owner for it. Only the explicit owned conversion below can do so.
closureSelectionInputs :: HydratedInterfaceClosure -> CapturedInterfaceInputs
closureSelectionInputs (HydratedInterfaceClosure rows) = CapturedInterfaceInputs (Map.map convert rows)
  where
    convert (VerifiedHydratedInterface artifact compiler body issuer,aliases) =
      (VerifiedExactInterface artifact (case compiler of
        OwnedHomeInterface owner -> CompletedHomeInterface owner
        UnownedThinHomeInterface home -> DecodedTypeInterface (hm_iface home)) body issuer,aliases)

hydratedClosureAsCapturedInputs :: HydratedInterfaceClosure -> Either InterfaceInputFailure CapturedInterfaceInputs
hydratedClosureAsCapturedInputs (HydratedInterfaceClosure rows) = CapturedInterfaceInputs <$> Map.traverseWithKey convert rows
  where
    convert key (VerifiedHydratedInterface artifact compiler body issuer,aliases) = case compiler of
      OwnedHomeInterface owner -> Right (VerifiedExactInterface artifact (CompletedHomeInterface owner) body issuer,aliases)
      UnownedThinHomeInterface _ -> Left (InterfaceUnownedThinHome key)

hydratedInterfaceProducts :: HydratedInterfaceClosure -> [(ExactIfaceArtifact,ArtifactBytes)]
hydratedInterfaceProducts (HydratedInterfaceClosure rows) =
  [(artifact,body) | (VerifiedHydratedInterface artifact _ body _,_) <- Map.elems rows]

capturedInputsAsOwnedClosure :: CapturedInterfaceInputs -> Either InterfaceInputFailure HydratedInterfaceClosure
capturedInputsAsOwnedClosure (CapturedInterfaceInputs rows) = HydratedInterfaceClosure <$> Map.traverseWithKey convert rows
  where
    convert key (VerifiedExactInterface artifact compiler body issuer,aliases) = case compiler of
      CompletedHomeInterface owner -> Right (VerifiedHydratedInterface artifact (OwnedHomeInterface owner) body issuer,aliases)
      _ -> Left (InterfaceUnownedThinHome key)

selectHydratedInterfaceInputs :: [ExactIfaceArtifact] -> HydratedInterfaceClosure
  -> Either InterfaceInputFailure HydratedInterfaceClosure
selectHydratedInterfaceInputs roots closure@(HydratedInterfaceClosure rows) = do
  CapturedInterfaceInputs selected <- selectCapturedInterfaceInputs (closureSelectionInputs closure) roots
  let requested = Map.fromList [((exactUnit artifact,exactModule artifact),artifact) | artifact <- roots]
      receiving key (VerifiedHydratedInterface artifact compiler body issuer,aliases) =
        let alias = Map.findWithDefault artifact key requested
            selectedArtifact = if sameExactInterfaceIdentity artifact alias then alias else artifact
        in (VerifiedHydratedInterface selectedArtifact compiler body issuer,aliases)
  pure (HydratedInterfaceClosure (Map.mapWithKey receiving (Map.restrictKeys rows (Map.keysSet selected))))

mergeHydratedInterfaceClosures :: [HydratedInterfaceClosure] -> Either InterfaceInputFailure HydratedInterfaceClosure
mergeHydratedInterfaceClosures closures = do
  captured <- mapM hydratedClosureAsCapturedInputs closures
  selected <- mergeCapturedInterfaceInputs captured
  capturedInputsAsOwnedClosure selected

-- Immutable product custody and the selected frontend allocation have separate
-- lifetimes: Make can retie details without replacing the captured product.
data HydratedPhaseHome
  = HydratedSelectedHome !HomeModInfo
  | HydratedBootShadowed !HomeModInfo

-- Selection rows retain their issuing artifact, so projections never need a
-- partial join with immutable custody. Every constructor issues both together.
data HydratedExactInterfaces = HydratedExactInterfaces
  { heiEnvironment :: !HscEnv
  , heiClosure :: !HydratedInterfaceClosure
  , heiPhaseHomes :: !(Map.Map (String,String) (ExactIfaceArtifact,HydratedPhaseHome))
  }

-- Allocation observations never select a home. HMI identities are diagnostic
-- hints (their hashes may collide); details equality remains the bind guard.
-- In particular, observing a boundary must not force its lazy details knot.
tracePhaseSelection :: HasCallStack => String -> Maybe PhaseHomeAuthority
  -> HydratedExactInterfaces -> HscEnv -> IO ()
tracePhaseSelection operation authority selected environment = do
  logger <- readLogger "tidepool.compiler.phase_home"
  tracePhaseSelectionWith logger operation authority selected environment

tracePhaseSelectionWith :: HasCallStack => Logger -> String -> Maybe PhaseHomeAuthority
  -> HydratedExactInterfaces -> HscEnv -> IO ()
tracePhaseSelectionWith logger operation authority selected environment =
  when (loggerEnabled logger LogTrace) $ do
    thread <- show <$> myThreadId
    let rows = Map.toAscList (heiPhaseHomes selected)
        count = Map.size (heiPhaseHomes selected)
        limit = 64
    logTrace logger "phase.selection" [("operation",LogText operation)
      ,("thread",LogText thread)
      ,("rows",LogInteger (fromIntegral count))
      ,("shown",LogInteger (fromIntegral (min limit count)))
      ,("truncated",LogBool (count > limit))
      ,("site",LogText (prettyCallStack callStack))]
    forM_ (take limit rows) $ \(key,(_,state)) -> do
      let expected = case state of
            HydratedSelectedHome home -> home
            HydratedBootShadowed home -> home
          roster = authority >>= Map.lookup (moduleName (mi_module (hm_iface expected))) . phaModuleHomes
      expectedIdentity <- evaluate expected >>= makeStableName
      present <- case lookupHpt (hsc_HPT environment) (moduleName (mi_module (hm_iface expected))) of
        Nothing -> pure [("present",LogBool False)]
        Just home -> do
          identity <- evaluate home >>= makeStableName
          pure [("present",LogBool True),("same_home",LogBool (expectedIdentity == identity))
            ,("current_home_hint",LogInteger (fromIntegral (hashStableName identity)))
            ,("same_metadata",LogBool (sameInterfaceMetadata expected home))]
      logTrace logger "phase.selection_home" ([("operation",LogText operation)
        ,("thread",LogText thread)
        ,("unit",LogText (fst key)),("module",LogText (snd key))
        ,("selection",LogText (case state of HydratedSelectedHome _ -> "ordinary"; HydratedBootShadowed _ -> "boot_shadowed"))
        ,("roster",LogText (case (authority,roster) of
            (Nothing,_) -> "not_observed"
            (Just _,Nothing) -> "unlisted"
            (_,Just (PhaseBootHome _)) -> "boot"
            (_,Just (PhaseInstalledOrdinaryHome _)) -> "installed"
            (_,Just (PhaseAvailableOrdinaryHome _)) -> "available"))
        ,("selected_home_hint",LogInteger (fromIntegral (hashStableName expectedIdentity)))] ++ present)

-- This observation exists only during one trace-enabled bind. Its marker
-- correlates events; it is never a compiler identity or an authority witness.
data PhaseBindObservation = PhaseBindObservation !Logger !String !String
  !(Set.Set (String,String))

phaseBindFields :: PhaseBindObservation -> [(String,LogValue)]
phaseBindFields (PhaseBindObservation _ thread marker _) =
  [("thread",LogText thread),("bind_observation",LogText marker)]

-- StableName does not retain its referent. Keep the actual evaluated results
-- alive across all comparisons, including a competing evaluation's local result.
withLiveObservation :: a -> IO b -> IO b
withLiveObservation value (IO action) = IO (\state -> keepAlive# value state action)

-- Keep each post-mismatch observation at an IO call boundary, separate from
-- the already-returned A/B values. This does not issue or install a home.
rereadHomeDetails :: HomeModInfo -> IO ModDetails
rereadHomeDetails home = evaluate (hm_details home)
{-# NOINLINE rereadHomeDetails #-}

-- A refused compilation must not wait on a contended lazy field merely to
-- improve its diagnostics. This is an observation budget, not a work limit.
detailsRereadBudgetMicros :: Int
detailsRereadBudgetMicros = 100000

-- The selected immutable HMI is the ordinary phase owner. Preserve both
-- details-field evaluations, then recognize that exact owner or the exact
-- details allocation shared by a different header/linkable view. Matching
-- interface metadata alone cannot establish either identity.
checkBoundOrdinaryHome :: HasCallStack => Maybe PhaseBindObservation -> (String,String)
  -> HomeModInfo -> HomeModInfo -> IO ()
checkBoundOrdinaryHome Nothing key expected present = do
  expectedDetails <- evaluate (hm_details expected) >>= makeStableName
  presentDetails <- evaluate (hm_details present) >>= makeStableName
  expectedHome <- evaluate expected >>= makeStableName
  presentHome <- evaluate present >>= makeStableName
  let sameHome = expectedHome == presentHome
      sameDetails = expectedDetails == presentDetails
  unless sameDetails (observeBoundOwnerComparison key sameHome)
  unless (sameHome || sameDetails) (refuseBoundDetails key)
checkBoundOrdinaryHome (Just observation@(PhaseBindObservation logger _ _ sampled)) key expected present = do
  valueA <- evaluate (hm_details expected)
  withLiveObservation valueA $ do
    nameA <- makeStableName valueA
    valueB <- evaluate (hm_details present)
    withLiveObservation valueB $ do
      nameB <- makeStableName valueB
      expectedHome <- evaluate expected >>= makeStableName
      presentHome <- evaluate present >>= makeStableName
      let sameHome = expectedHome == presentHome
          sameDetails = nameA == nameB
          fields = phaseBindFields observation ++
            [("unit",LogText (fst key)),("module",LogText (snd key))
            ,("selection",LogText "ordinary"),("same_home",LogBool sameHome)
            ,("same_details",LogBool sameDetails)
            ,("owner_permitted",LogBool (sameHome || sameDetails))
            ,("selected_details_hint",LogInteger (fromIntegral (hashStableName nameA)))
            ,("current_details_hint",LogInteger (fromIntegral (hashStableName nameB)))
            ,("site",LogText (prettyCallStack callStack))]
      when (key `Set.member` sampled || not sameDetails) $
        logTrace logger "phase.bind_details" fields
      unless sameDetails (observeBoundOwnerComparison key sameHome)
      unless (sameHome || sameDetails) $ do
        -- The owner refusal is fixed before these bounded rereads. Their
        -- outcome cannot admit the environment or replace its typed conflict.
        outcome <- trySynchronous $ timeout detailsRereadBudgetMicros $ do
          valueC <- rereadHomeDetails expected
          withLiveObservation valueC $ do
            nameC <- makeStableName valueC
            valueD <- rereadHomeDetails present
            withLiveObservation valueD $ do
              nameD <- makeStableName valueD
              logTrace logger "phase.bind_reread" (fields ++
                [("same_reread_details",LogBool (nameC == nameD))
                ,("a_equals_c",LogBool (nameA == nameC)),("a_equals_d",LogBool (nameA == nameD))
                ,("b_equals_c",LogBool (nameB == nameC)),("b_equals_d",LogBool (nameB == nameD))
                ,("reread_selected_details_hint",LogInteger (fromIntegral (hashStableName nameC)))
                ,("reread_current_details_hint",LogInteger (fromIntegral (hashStableName nameD)))])
        case outcome of
          Left failure -> logTrace logger "phase.bind_reread_failed"
            (fields ++ [("detail",LogText (show failure))])
          Right Nothing -> logTrace logger "phase.bind_reread_timeout"
            (fields ++ [("budget_microseconds",LogInteger (fromIntegral detailsRereadBudgetMicros))])
          Right (Just ()) -> pure ()
        refuseBoundDetails key

-- Record unequal evaluated details and the exact owner decision with bounded
-- diagnostics even when full tracing is disabled.
observeBoundOwnerComparison :: HasCallStack => (String,String) -> Bool -> IO ()
observeBoundOwnerComparison key sameHome = do
  thread <- show <$> myThreadId
  logEvent (newLogger "tidepool.compiler.phase_home" LogWarn) LogWarn "phase.bind_owner_comparison"
    [("unit",LogText (fst key)),("module",LogText (snd key)),("thread",LogText thread)
    ,("same_home",LogBool sameHome),("same_details",LogBool False)
    ,("owner_permitted",LogBool sameHome),("site",LogText (prettyCallStack callStack))]

traceBootDetails :: HasCallStack => PhaseBindObservation -> (String,String)
  -> StableName ModDetails -> StableName ModDetails -> IO ()
traceBootDetails observation@(PhaseBindObservation logger _ _ sampled) key expected present =
  when (key `Set.member` sampled || expected /= present) $
    logTrace logger "phase.bind_details" (phaseBindFields observation ++
      [("unit",LogText (fst key)),("module",LogText (snd key))
      ,("selection",LogText "boot_shadowed"),("same_details",LogBool (expected == present))
      ,("selected_details_hint",LogInteger (fromIntegral (hashStableName expected)))
      ,("current_details_hint",LogInteger (fromIntegral (hashStableName present)))
      ,("site",LogText (prettyCallStack callStack))])

refuseBoundDetails :: (String,String) -> IO result
refuseBoundDetails key =
  throwIO (InterfacePhaseHomeConflict key (PhaseHomeDetailsAllocationChanged BindHydratedPhase))

hydratedExactEnvironment :: HydratedExactInterfaces -> HscEnv
hydratedExactEnvironment = heiEnvironment

hydratedExactInputs :: HydratedExactInterfaces -> HydratedInterfaceClosure
hydratedExactInputs = heiClosure

hydratedExactInterfaces :: HydratedExactInterfaces -> [(ExactIfaceArtifact,HomeModInfo)]
hydratedExactInterfaces HydratedExactInterfaces {heiPhaseHomes=homes} =
  [(artifact,home) | (artifact,HydratedSelectedHome home) <- Map.elems homes]

-- Selection happens before the shared hydrator ties lazy ModDetails knots.
-- Bare HPT membership authenticates neither a phase allocation nor its knot.
selectPreKnotHome :: Maybe PhaseHomeAuthority -> HscEnv -> VerifiedExactInterface -> IO HscEnv
selectPreKnotHome authority environment selected@(VerifiedExactInterface artifact product' _ _) = do
  let (_,iface) = verifiedExactInterface selected
      owner = mi_module iface
      key = (exactUnit artifact,exactModule artifact)
      wantedHash = mi_iface_hash (mi_final_exts iface)
      matches home = mi_module (hm_iface home) == owner
        && mi_hsc_src (hm_iface home) == HsSrcFile
        && mi_iface_hash (mi_final_exts (hm_iface home)) == wantedHash
      refuse :: PhaseHomeConflictReason -> IO result
      refuse reason = throwIO (InterfacePhaseHomeConflict key reason)
      metadataConflict home = PhaseHomeMetadataMismatch SelectPreKnotHome
        (phaseHomeInterfaceMetadata iface)
        (phaseHomeMetadata home)
      install home = pure (hscUpdateHPT (\table -> addToHpt table (moduleName owner) home) environment)
      checkExisting = forM_ (lookupHpt (hsc_HPT environment) (moduleName owner)) $ \home ->
        unless (matches home) (refuse (metadataConflict home))
      clean home = home { hm_linkable = emptyHomeModInfoLinkable }
      admitted = authority >>= Map.lookup (moduleName owner) . phaModuleHomes
      selectAdmitted home = do
        unless (matches home) (refuse (metadataConflict home))
        unless (wantedHash /= fingerprint0) (refuse (PhaseHomeZeroFingerprint SelectPreKnotHome))
        case admitted of
          Just (PhaseAvailableOrdinaryHome _) -> do
            timing <- readTimingEnabled
            emitCount timing ("phase_hydration.available_pre_knot_missing." ++ fst key ++ ":" ++ snd key)
              (case lookupHpt (hsc_HPT environment) (moduleName owner) of Nothing -> 1; Just _ -> 0)
          _ -> pure ()
        install home
      installCompleted home = install $ case (authority,lookupHpt (hsc_HPT environment) (moduleName owner)) of
        (Just _,Just present) -> home {hm_linkable=hm_linkable present}
        _ -> clean home
      freshDecoded = do
        checkExisting
        case authority of
          Nothing -> pure (hscUpdateHPT (\table -> delFromHpt table (moduleName owner)) environment)
          Just _ -> do
            timing <- readTimingEnabled
            emitCount timing ("phase_hydration.unlisted_matching_pre_knot." ++ fst key ++ ":" ++ snd key)
              (case lookupHpt (hsc_HPT environment) (moduleName owner) of Nothing -> 0; Just _ -> 1)
            pure environment
  unless (mi_hsc_src iface == HsSrcFile)
    (refuse (PhaseHomeSourceKindMismatch SelectPreKnotHome (mi_hsc_src iface)))
  case product' of
    CompletedHomeInterface completed -> do
      let home = completedInterfaceHome completed
      case completed of
        SessionHomeInterface capture -> do
          let (_,captured) = capturedSessionCompilerProduct capture
          expected <- evaluate (hm_iface captured) >>= makeStableName
          actual <- evaluate (hm_iface home) >>= makeStableName
          unless (checkedValueOwner artifact) (refuse (PhaseHomeCheckedValueOwnerRequired SelectPreKnotHome))
          unless (expected == actual) (refuse (PhaseHomeInterfaceAllocationChanged SelectPreKnotHome))
          forM_ (lookupHpt (hsc_HPT environment) (moduleName owner)) $ \present -> do
            checkExisting
            presentIdentity <- evaluate (hm_iface present) >>= makeStableName
            unless (presentIdentity == expected) (refuse (PhaseHomeInterfaceAllocationChanged SelectPreKnotHome))
            checkInstalledInterfaceAllocation SelectPreKnotHome key completed present
          installCompleted home
        _ -> do
          unless (wantedHash /= fingerprint0) (refuse (PhaseHomeZeroFingerprint SelectPreKnotHome))
          case admitted of
            Just (PhaseBootHome _) -> refuse (PhaseHomeBootConflict SelectPreKnotHome)
            Just (PhaseInstalledOrdinaryHome present) -> selectAdmitted present
            Just (PhaseAvailableOrdinaryHome present) -> selectAdmitted (clean present)
            Nothing -> do
              checkExisting
              case authority of
                Nothing -> pure ()
                Just _ -> do
                  timing <- readTimingEnabled
                  emitCount timing ("phase_hydration.completed_unlisted_missing." ++ fst key ++ ":" ++ snd key)
                    (case lookupHpt (hsc_HPT environment) (moduleName owner) of Nothing -> 1; Just _ -> 0)
              installCompleted home
    DecodedCheckedValueInterface {} -> do
      unless (checkedValueOwner artifact) (refuse (PhaseHomeCheckedValueOwnerRequired SelectPreKnotHome))
      case admitted of
        Just _ -> refuse (PhaseHomeDecodedValueAlreadyAdmitted SelectPreKnotHome)
        Nothing -> freshDecoded
    DecodedTypeInterface _ -> do
      -- Ordinary Originals can have Session-shaped names. Their typed product
      -- owns ordinary hydration; spelling does not confer checked-value status.
      case admitted of
        Just (PhaseBootHome _) -> refuse (PhaseHomeBootConflict SelectPreKnotHome)
        Just (PhaseInstalledOrdinaryHome present) -> selectAdmitted present
        Just (PhaseAvailableOrdinaryHome present) -> selectAdmitted (clean present)
        Nothing -> case authority of
          Nothing | wantedHash /= fingerprint0 -> pure environment
          _ -> freshDecoded

-- Custody may be broad, but each hydration borrows only the closure selected
-- by this consumer. Unrelated accumulated homes cannot widen its query HPT.
hydrateInterfaceInputsWithPrior :: HscEnv -> HydratedInterfaceClosure -> CapturedInterfaceInputs -> IO HydratedExactInterfaces
hydrateInterfaceInputsWithPrior environment prior incoming = do
  selected <- selectInterfaceInputsWithPrior prior incoming
  hydrateInterfaceInputs environment selected

hydrateInterfaceInputsWithPriorForPhase :: PhaseHomeAuthority -> HydratedInterfaceClosure -> CapturedInterfaceInputs -> IO HydratedExactInterfaces
hydrateInterfaceInputsWithPriorForPhase authority prior incoming = do
  selected <- selectInterfaceInputsWithPrior prior incoming
  hydrateInterfaceInputsForPhase authority selected

selectInterfaceInputsWithPrior :: HydratedInterfaceClosure -> CapturedInterfaceInputs -> IO CapturedInterfaceInputs
selectInterfaceInputsWithPrior prior incoming = do
  private <- either throwIO pure (hydratedClosureAsCapturedInputs prior)
  let keys = Set.fromList [(exactUnit artifact,exactModule artifact)
        | product' <- verifiedInterfaceProducts incoming,let (artifact,_) = verifiedExactInterface product']
      available = [(exactUnit artifact,exactModule artifact)
        | product' <- verifiedInterfaceProducts private,let (artifact,_) = verifiedExactInterface product'
        , (exactUnit artifact,exactModule artifact) `Set.member` keys]
  retained <- either throwIO pure (selectCapturedInterfaceOwners private available)
  either throwIO pure (mergeCapturedInterfaceInputs [incoming,retained])

hydrateInterfaceInputs :: HscEnv -> CapturedInterfaceInputs -> IO HydratedExactInterfaces
hydrateInterfaceInputs = hydrateInterfaceInputsMaybe Nothing

hydrateInterfaceInputsForPhase :: PhaseHomeAuthority -> CapturedInterfaceInputs -> IO HydratedExactInterfaces
hydrateInterfaceInputsForPhase authority = hydrateInterfaceInputsMaybe (Just authority) (phaEnvironment authority)

hydrateInterfaceInputsMaybe :: HasCallStack => Maybe PhaseHomeAuthority -> HscEnv -> CapturedInterfaceInputs -> IO HydratedExactInterfaces
hydrateInterfaceInputsMaybe authority env inputs@(CapturedInterfaceInputs rows) = do
  let verified = verifiedInterfaceProducts inputs
  forM_ verified $ \(VerifiedExactInterface _ _ _ issuer) ->
    unless (issuer == nameCacheIdentity (hsc_NC env))
      (throwIO InterfaceNameCacheMismatch)
  initial <- foldM (selectPreKnotHome authority) env verified
  let pending = [(iface,reuse) | VerifiedExactInterface _ product' _ _ <- verified
        , (iface,reuse) <- case product' of
            DecodedTypeInterface decoded -> [(decoded,case authority of
              Just phase | moduleName (mi_module decoded) `Map.notMember` phaModuleHomes phase -> FreshInterfaceDetails
              _ -> ReuseMatchingDetails)]
            DecodedCheckedValueInterface _ decoded _ -> [(decoded,FreshInterfaceDetails)]
            _ -> []]
  ordinary <- hydrateOriginalInterfacesWithReuse initial pending
  (completed,checked) <- foldM (\(current,captures) selected -> case selected of
    VerifiedExactInterface artifact (DecodedCheckedValueInterface session iface packages) body _ -> do
      capture <- captureHydratedSessionInterface session iface body packages (exactRequirements artifact) current
      pure (current,Map.insert (exactUnit artifact,exactModule artifact) capture captures)
    _ -> pure (current,captures)) (ordinary,Map.empty) verified
  hydrated <- Map.traverseWithKey (\key (selected@(VerifiedExactInterface artifact product' body issuer),aliases) -> do
    let (_,iface) = verifiedExactInterface selected
    home <- maybe (throwIO (InterfaceHydratedHomeMissing key)) pure
      (lookupHpt (hsc_HPT completed) (moduleName (mi_module iface)))
    unless (mi_module (hm_iface home) == mi_module iface
        && mi_hsc_src (hm_iface home) == mi_hsc_src iface
        && mi_iface_hash (mi_final_exts (hm_iface home)) == mi_iface_hash (mi_final_exts iface))
      (throwIO (InterfaceHydratedHomeMismatch key))
    compiler <- case product' of
      CompletedHomeInterface owner -> pure (OwnedHomeInterface owner)
      DecodedCheckedValueInterface{} -> case Map.lookup key checked of
        Just capture -> pure (OwnedHomeInterface (SessionHomeInterface capture))
        Nothing -> throwIO (InterfaceUnownedThinHome key)
      DecodedTypeInterface _ | mi_iface_hash (mi_final_exts iface) == fingerprint0 -> pure (UnownedThinHomeInterface home)
      DecodedTypeInterface _ -> OwnedHomeInterface <$> makeHydratedOriginalInterface home
    pure ((VerifiedHydratedInterface artifact compiler body issuer,aliases),(artifact,HydratedSelectedHome home))) rows
  let selected = HydratedExactInterfaces
        { heiEnvironment = completed
        , heiClosure = HydratedInterfaceClosure (Map.map fst hydrated)
        , heiPhaseHomes = Map.map snd hydrated
        }
  tracePhaseSelection "hydrate.completed" authority selected completed
  pure selected

-- Completion assembly is retain-only: no decoded product may enter this route.
completedInputsAsHydratedClosure :: HscEnv -> CapturedInterfaceInputs -> IO HydratedInterfaceClosure
completedInputsAsHydratedClosure environment inputs@(CapturedInterfaceInputs rows) = do
  forM_ (Map.elems rows) $ \(VerifiedExactInterface _ _ _ issuer,_) ->
    unless (issuer == nameCacheIdentity (hsc_NC environment))
      (throwIO InterfaceNameCacheMismatch)
  either throwIO pure (capturedInputsAsOwnedClosure inputs)

-- Phase installation selects completed custody using the issued home roster.
-- There are no pending decoded interfaces, so this transition ties no new knot.
installCompletedInterfaceInputsForPhase :: PhaseHomeAuthority -> HydratedInterfaceClosure -> IO HydratedExactInterfaces
installCompletedInterfaceInputsForPhase authority closure = do
  inputs <- either throwIO pure (hydratedClosureAsCapturedInputs closure)
  hydrateInterfaceInputsForPhase authority inputs

-- Broad support can be passive while Make owns a boot home. A demanded
-- ordinary import cannot consume that shadowed custody.
restoreHydratedInterfacePhase :: PhaseHomeAuthority -> HydratedExactInterfaces -> IO HydratedExactInterfaces
restoreHydratedInterfacePhase authority previous = do
  requireSameHydrationIssuer (heiEnvironment previous) (phaEnvironment authority)
  tracePhaseSelection "restore.before" (Just authority) previous (phaEnvironment authority)
  restoreCompletedInterfaceInputsForPhase authority (heiClosure previous)

restoreCompletedInterfaceInputsForPhase :: PhaseHomeAuthority -> HydratedInterfaceClosure -> IO HydratedExactInterfaces
restoreCompletedInterfaceInputsForPhase authority closure@(HydratedInterfaceClosure rows) = do
  let target = phaEnvironment authority
  forM_ (Map.elems rows) $ \(VerifiedHydratedInterface _ _ _ issuer,_) ->
    unless (issuer == nameCacheIdentity (hsc_NC target))
      (throwIO InterfaceNameCacheMismatch)
  (environment,homes) <- foldM select (target,Map.empty) (Map.toAscList rows)
  let selected = HydratedExactInterfaces {heiEnvironment=environment,heiClosure=closure,heiPhaseHomes=homes}
  tracePhaseSelection "restore.completed" (Just authority) selected environment
  pure selected
  where
    select (current,homes) (key,(VerifiedHydratedInterface artifact compiler body issuer,_)) = do
      owner <- case compiler of
        OwnedHomeInterface completed -> pure completed
        UnownedThinHomeInterface _ -> throwIO (InterfaceUnownedThinHome key)
      let module' = mi_module (hm_iface (completedInterfaceHome owner))
      case Map.lookup (moduleName module') (phaModuleHomes authority) of
        Just (PhaseBootHome boot)
          | module' `Set.member` phaDirectOrdinaryImports authority ->
              throwIO (InterfacePhaseHomeConflict key (PhaseHomeBootConflict RestoreCompletedPhase))
          | otherwise -> do
              unless (mi_module (hm_iface boot) == module')
                (throwIO (InterfacePhaseHomeConflict key (PhaseHomeMetadataMismatch RestoreCompletedPhase
                  (phaseHomeMetadata (completedInterfaceHome owner)) (phaseHomeMetadata boot))))
              pure (current,Map.insert key (artifact,HydratedBootShadowed boot) homes)
        _ -> do
          next <- selectPreKnotHome (Just authority) current
            (VerifiedExactInterface artifact (CompletedHomeInterface owner) body issuer)
          home <- maybe (throwIO (InterfaceHydratedHomeMissing key)) pure
            (lookupHpt (hsc_HPT next) (moduleName module'))
          pure (next,Map.insert key (artifact,HydratedSelectedHome home) homes)

-- Binding observes a settled environment against the selected handle, rather
-- than comparing an ordinary phase retie to immutable product custody.
bindHydratedInterfacePhase :: HasCallStack => HydratedExactInterfaces -> HscEnv -> IO HydratedExactInterfaces
bindHydratedInterfacePhase previous@HydratedExactInterfaces {heiClosure=closure@(HydratedInterfaceClosure rows),heiPhaseHomes=homes} environment = do
  requireSameHydrationIssuer (heiEnvironment previous) environment
  logger <- readLogger "tidepool.compiler.phase_home"
  observation <- if loggerEnabled logger LogTrace then do
      thread <- show <$> myThreadId
      marker <- show <$> getMonotonicTimeNSec
      let current = PhaseBindObservation logger thread marker (Set.fromList (take 64 (Map.keys rows)))
      logTrace logger "phase.bind_begin" (phaseBindFields current ++
        [("rows",LogInteger (fromIntegral (Map.size rows))),("site",LogText (prettyCallStack callStack))])
      pure (Just current)
    else pure Nothing
  tracePhaseSelectionWith logger "bind.before" Nothing previous environment
  selected <- Map.traverseWithKey (\key (VerifiedHydratedInterface artifact compiler _ _,_) -> do
    state <- maybe (throwIO (InterfaceHydratedHomeMissing key)) (pure . snd) (Map.lookup key homes)
    case state of
      HydratedBootShadowed boot -> do
        present <- maybe (throwIO (InterfaceHydratedHomeMissing key)) pure
          (lookupHpt (hsc_HPT environment) (mkModuleName (exactModule artifact)))
        unless (mi_module (hm_iface present) == mkModule (stringToUnit (exactUnit artifact)) (mkModuleName (exactModule artifact))
            && mi_hsc_src (hm_iface present) == HsBootFile)
          (throwIO (InterfacePhaseHomeConflict key (PhaseHomeMetadataMismatch BindHydratedPhase
            (phaseHomeMetadata boot) (phaseHomeMetadata present))))
        unless (mi_iface_hash (mi_final_exts (hm_iface present)) /= fingerprint0)
          (throwIO (InterfacePhaseHomeConflict key (PhaseHomeZeroFingerprint BindHydratedPhase)))
        expectedDetails <- evaluate (hm_details boot) >>= makeStableName
        presentDetails <- evaluate (hm_details present) >>= makeStableName
        forM_ observation $ \current -> traceBootDetails current key expectedDetails presentDetails
        unless (sameInterfaceMetadata boot present)
          (throwIO (InterfacePhaseHomeConflict key (PhaseHomeMetadataMismatch BindHydratedPhase
            (phaseHomeMetadata boot) (phaseHomeMetadata present))))
        unless (expectedDetails == presentDetails) (refuseBoundDetails key)
        pure (artifact,HydratedBootShadowed present)
      HydratedSelectedHome expected -> do
        owner <- case compiler of
          OwnedHomeInterface completed -> pure completed
          UnownedThinHomeInterface _ -> throwIO (InterfaceUnownedThinHome key)
        present <- maybe (throwIO (InterfaceHydratedHomeMissing key)) pure
          (lookupHpt (hsc_HPT environment) (moduleName (mi_module (hm_iface expected))))
        unless (sameInterfaceMetadata expected present)
          (throwIO (InterfacePhaseHomeConflict key (PhaseHomeMetadataMismatch BindHydratedPhase
            (phaseHomeMetadata expected) (phaseHomeMetadata present))))
        case owner of
          SessionHomeInterface _ -> checkInstalledInterfaceAllocation BindHydratedPhase key owner present
          _ -> do
            checkBoundOrdinaryHome observation key expected present
        pure (artifact,HydratedSelectedHome present)) rows
  pure HydratedExactInterfaces {heiEnvironment=environment,heiClosure=closure,heiPhaseHomes=selected}

-- Compose only already-issued selections in one settled environment. Custody
-- aliases merge through their existing authenticator; selection comes from the
-- bound handles rather than a fresh projection from the HPT.
-- The target's alias resolver consumes the same binding as the merged phase.
bindAndMergeHydratedInterfacePhases :: HasCallStack => HscEnv -> HydratedExactInterfaces
  -> [HydratedExactInterfaces] -> IO (HydratedExactInterfaces,HydratedExactInterfaces)
bindAndMergeHydratedInterfacePhases environment target support = do
  selectedTarget <- bindHydratedInterfacePhase target environment
  bound <- (selectedTarget :) <$> mapM (`bindHydratedInterfacePhase` environment) support
  closure@(HydratedInterfaceClosure rows) <- either throwIO pure
    (mergeHydratedInterfaceClosures (map hydratedExactInputs bound))
  -- Every shared row now names the same actual installed allocation.
  let selected = Map.unions (map heiPhaseHomes bound)
  homes <- Map.traverseWithKey (\key (VerifiedHydratedInterface artifact _ _ _,_) -> do
    (_,state) <- maybe (throwIO (InterfaceHydratedHomeMissing key)) pure (Map.lookup key selected)
    pure (artifact,state)) rows
  pure (selectedTarget,HydratedExactInterfaces {heiEnvironment=environment,heiClosure=closure,heiPhaseHomes=homes})

-- Imported products retain their actual selected phase allocation. Newly
-- completed rows still pass the strict installed-allocation owner, so this
-- transition neither installs a missing home nor authorizes a new details knot.
retainPhaseSelectedInterfaceInputs :: HscEnv -> HydratedExactInterfaces -> HydratedInterfaceClosure
  -> IO HydratedExactInterfaces
retainPhaseSelectedInterfaceInputs environment previous closure@(HydratedInterfaceClosure rows) = do
  bound <- bindHydratedInterfacePhase previous environment
  let HydratedInterfaceClosure priorRows = hydratedExactInputs bound
      imported = Map.restrictKeys rows (Map.keysSet priorRows)
      fresh = Map.withoutKeys rows (Map.keysSet priorRows)
      !issuer = nameCacheIdentity (hsc_NC environment)
  -- Completion can issue a new receiving alias while retaining old aliases.
  -- Authenticate that alias with its actual completion owner, and borrow using
  -- the prior handle's own issued alias.
  _ <- either throwIO pure (selectCapturedInterfaceInputs (closureSelectionInputs closure)
    [artifact | (VerifiedHydratedInterface artifact _ _ _,_) <- Map.elems imported])
  importedHomes <- Map.traverseWithKey (\key (VerifiedHydratedInterface artifact compiler body actualIssuer,_) -> do
    unless (actualIssuer == issuer) (throwIO InterfaceNameCacheMismatch)
    (priorArtifact,state) <- maybe (throwIO (InterfaceHydratedHomeMissing key)) pure
      (Map.lookup key (heiPhaseHomes bound))
    (verified,_) <- either (const (throwIO (InterfaceInputSelectionMismatch key))) pure
      (hydratedInterfaceProduct bound priorArtifact)
    unless (sameExactInterfaceIdentity priorArtifact artifact && verifiedExactInterfaceBody verified == body)
      (throwIO (InterfaceInputConflict key))
    let compatible = case (verified,compiler) of
          (VerifiedExactInterface _ (CompletedHomeInterface previousOwner) _ _,OwnedHomeInterface currentOwner)
            | sameCompletedInterfaceOwner previousOwner currentOwner -> True
          (VerifiedExactInterface _ (CompletedHomeInterface HydratedOriginalInterface{}) _ _,
            OwnedHomeInterface FinalizedHomeInterface{}) -> True
          _ -> False
    unless compatible (throwIO (InterfaceCompletedOwnerConflict key))
    pure (artifact,state)) imported
  retained <- bindHydratedInterfacePhase HydratedExactInterfaces
    {heiEnvironment=environment,heiClosure=HydratedInterfaceClosure imported,heiPhaseHomes=importedHomes} environment
  completed <- retainInstalledInterfaceInputs environment (HydratedInterfaceClosure fresh)
  pure HydratedExactInterfaces
    { heiEnvironment=environment,heiClosure=closure
    , heiPhaseHomes=Map.union (heiPhaseHomes retained) (heiPhaseHomes completed) }

sameInterfaceMetadata :: HomeModInfo -> HomeModInfo -> Bool
sameInterfaceMetadata expected actual =
  mi_module (hm_iface expected) == mi_module (hm_iface actual)
    && mi_hsc_src (hm_iface expected) == mi_hsc_src (hm_iface actual)
    && mi_iface_hash (mi_final_exts (hm_iface expected)) == mi_iface_hash (mi_final_exts (hm_iface actual))

requireSameHydrationIssuer :: HscEnv -> HscEnv -> IO ()
requireSameHydrationIssuer original next =
  unless (nameCacheIdentity (hsc_NC original)
      == nameCacheIdentity (hsc_NC next))
    (throwIO InterfaceNameCacheMismatch)

-- Only selected typed ordinary products can add an installed ordinary home.
-- Session captures remain outside the ordinary roster regardless of their hash
-- or module spelling.
advancePhaseHomeAuthority :: PhaseHomeAuthority -> HydratedExactInterfaces -> IO PhaseHomeAuthority
advancePhaseHomeAuthority authority selected = do
  tracePhaseSelection "authority.before" (Just authority) selected (phaEnvironment authority)
  ordinary <- hydratedOrdinaryInterfaces (phaEnvironment authority) selected
  let admitted = foldr (\(_,home) -> Map.insert (moduleName (mi_module (hm_iface home)))
        (PhaseInstalledOrdinaryHome home)) (phaModuleHomes authority) ordinary
  let advanced = authority {phaEnvironment=heiEnvironment selected,phaModuleHomes=admitted}
  tracePhaseSelection "authority.completed" (Just advanced) selected (phaEnvironment advanced)
  pure advanced

-- A read-only projection of typed ordinary selections. This issues no phase
-- preference: the compiler owner must admit a completed roster under its own
-- current source and allocation guards. Captured Session products stay distinct.
hydratedOrdinaryInterfaces :: HscEnv -> HydratedExactInterfaces -> IO [(ExactIfaceArtifact,HomeModInfo)]
hydratedOrdinaryInterfaces environment selected@HydratedExactInterfaces {heiClosure=HydratedInterfaceClosure rows,heiPhaseHomes=homes} = do
  requireSameHydrationIssuer environment (heiEnvironment selected)
  foldM step [] (Map.toAscList rows)
  where
    step selected (key,(VerifiedHydratedInterface artifact compiler _ _,_)) = do
      state <- maybe (throwIO (InterfaceHydratedHomeMissing key)) (pure . snd) (Map.lookup key homes)
      case (compiler,state) of
        (OwnedHomeInterface (SessionHomeInterface _),_) -> pure selected
        (_,HydratedBootShadowed _) -> pure selected
        (OwnedHomeInterface _,HydratedSelectedHome home) -> do
          unless (mi_hsc_src (hm_iface home) == HsSrcFile)
            (throwIO (InterfacePhaseHomeConflict key
              (PhaseHomeSourceKindMismatch ProjectOrdinaryHomes (mi_hsc_src (hm_iface home)))))
          unless (mi_iface_hash (mi_final_exts (hm_iface home)) /= fingerprint0)
            (throwIO (InterfacePhaseHomeConflict key (PhaseHomeZeroFingerprint ProjectOrdinaryHomes)))
          pure ((artifact,home):selected)
        (UnownedThinHomeInterface _,_) -> throwIO (InterfaceUnownedThinHome key)

-- Lexical installation and plugin changes preserve every actual HPT allocation.
-- Injection has its own transition because it legitimately adds captured homes.
advancePhaseAuthorityEnvironment :: PhaseHomeAuthority -> HscEnv -> IO PhaseHomeAuthority
advancePhaseAuthorityEnvironment authority environment = do
  requirePreservedPhaseHomes Set.empty (phaEnvironment authority) environment
  pure authority {phaEnvironment=environment}

admitInjectedSessionPhase :: PhaseHomeAuthority -> HscEnv -> [CapturedSessionInterface] -> IO PhaseHomeAuthority
admitInjectedSessionPhase authority environment captures = do
  let owners = Set.fromList [moduleName (mi_module (hm_iface home)) | capture <- captures
        ,let (_,home) = capturedSessionCompilerProduct capture]
  requirePreservedPhaseHomes owners (phaEnvironment authority) environment
  forM_ captures $ \capture -> do
    let (issuer,expected) = capturedSessionCompilerProduct capture
        owner = mi_module (hm_iface expected)
        key = (unitString (moduleUnit owner),moduleNameString (moduleName owner))
    unless (issuer == nameCacheIdentity (hsc_NC environment))
      (throwIO InterfaceNameCacheMismatch)
    present <- maybe (throwIO (InterfaceHydratedHomeMissing key)) pure
      (lookupHpt (hsc_HPT environment) (moduleName owner))
    unless (sameInterfaceMetadata expected present)
      (throwIO (InterfacePhaseHomeConflict key (PhaseHomeMetadataMismatch InjectSessionPhase
        (phaseHomeMetadata expected) (phaseHomeMetadata present))))
    checkInstalledInterfaceAllocation InjectSessionPhase key (SessionHomeInterface capture) present
  pure authority {phaEnvironment=environment,phaModuleHomes=Map.withoutKeys (phaModuleHomes authority) owners}

requirePreservedPhaseHomes :: Set.Set ModuleName -> HscEnv -> HscEnv -> IO ()
requirePreservedPhaseHomes added original next = do
  requireSameHydrationIssuer original next
  -- Graph and plugin updates share the immutable HPT. Its identity proves
  -- membership and every HMI allocation together. A different root, even
  -- with identical interface fingerprints, still requires the full check.
  prior <- evaluate (hsc_HPT original) >>= makeStableName
  current <- evaluate (hsc_HPT next) >>= makeStableName
  unless (prior == current) (comparePhaseHomes added original next)

comparePhaseHomes :: Set.Set ModuleName -> HscEnv -> HscEnv -> IO ()
comparePhaseHomes added original next = do
  let before = Map.fromList [(moduleName (mi_module (hm_iface home)),home) | home <- eltsHpt (hsc_HPT original)]
      after = Map.fromList [(moduleName (mi_module (hm_iface home)),home) | home <- eltsHpt (hsc_HPT next)]
  let previousNames = Map.keysSet before `Set.difference` added
      currentNames = Map.keysSet after `Set.difference` added
      changedNames = (previousNames `Set.difference` currentNames)
        `Set.union` (currentNames `Set.difference` previousNames)
  forM_ (Set.toAscList changedNames) $ \name ->
    throwIO (InterfacePhaseHomeConflict
      (unitString (homeUnitAsUnit (hsc_home_unit original)),moduleNameString name)
      (PhaseHomeMembershipChanged PreservePhaseHomes
        (if name `Map.member` before then PhaseHomeRemoved else PhaseHomeAdded)))
  forM_ (Map.toAscList before) $ \(name,home) -> unless (name `Set.member` added) $ do
    let owner = mi_module (hm_iface home)
        key = (unitString (moduleUnit owner),moduleNameString name)
    present <- maybe (throwIO (InterfaceHydratedHomeMissing key)) pure (Map.lookup name after)
    oldAllocation <- evaluate home >>= makeStableName
    newAllocation <- evaluate present >>= makeStableName
    unless (oldAllocation == newAllocation)
      (throwIO (InterfacePhaseHomeConflict key (PhaseHomeAllocationChanged PreservePhaseHomes
        (phaseHomeMetadata home) (phaseHomeMetadata present))))

-- Ordinary interface views can have different header objects while retaining
-- the exact details knot. A Session capture additionally owns its interface
-- allocation. Neither case compares or replaces the installed linkable.
checkInstalledInterfaceAllocation :: PhaseHomeOperation -> (String,String) -> CompletedInterfaceOwner -> HomeModInfo -> IO ()
checkInstalledInterfaceAllocation operation key owner present = do
  let expected = completedInterfaceHome owner
  expectedInterface <- evaluate (hm_iface expected) >>= makeStableName
  presentInterface <- evaluate (hm_iface present) >>= makeStableName
  expectedDetails <- evaluate (hm_details expected) >>= makeStableName
  presentDetails <- evaluate (hm_details present) >>= makeStableName
  let sameInterface = expectedInterface == presentInterface
      sameDetails = expectedDetails == presentDetails
      failure = case owner of
        SessionHomeInterface _ -> case (sameInterface,sameDetails) of
          (True,True) -> Nothing
          (False,True) -> Just (InterfacePhaseHomeConflict key
            (PhaseHomeSessionAllocationChanged operation InterfaceOnly))
          (True,False) -> Just (InterfacePhaseHomeConflict key
            (PhaseHomeSessionAllocationChanged operation DetailsOnly))
          (False,False) -> Just (InterfacePhaseHomeConflict key
            (PhaseHomeSessionAllocationChanged operation InterfaceAndDetails))
        HydratedOriginalInterface {} ->
          if sameDetails then Nothing else Just (InterfaceCompletedOwnerConflict key)
        FinalizedHomeInterface {} ->
          if sameDetails then Nothing else Just (InterfaceCompletedOwnerConflict key)
      suffix = fst key ++ ":" ++ snd key
  forM_ failure $ \conflict -> do
    timing <- readTimingEnabled
    emitCount timing ("interface_retention.iface_allocation_mismatch." ++ suffix)
      (if sameInterface then 0 else 1)
    emitCount timing ("interface_retention.details_allocation_mismatch." ++ suffix)
      (if sameDetails then 0 else 1)
    throwIO conflict
  unless sameInterface $ do
    timing <- readTimingEnabled
    emitCount timing ("interface_retention.ordinary_header_view." ++ suffix) 1

-- Retention only observes installed allocations. Missing homes require an
-- explicit installation transition; equal fingerprints do not identify a knot.
retainInstalledInterfaceInputs :: HscEnv -> HydratedInterfaceClosure -> IO HydratedExactInterfaces
retainInstalledInterfaceInputs environment closure@(HydratedInterfaceClosure rows) = do
  homes <- Map.traverseWithKey (\key (VerifiedHydratedInterface artifact compiler _ issuer,_) -> do
    unless (issuer == nameCacheIdentity (hsc_NC environment))
      (throwIO InterfaceNameCacheMismatch)
    owner <- case compiler of
      OwnedHomeInterface completed -> pure completed
      UnownedThinHomeInterface _ -> throwIO (InterfaceUnownedThinHome key)
    let expected = completedInterfaceHome owner
        interface = hm_iface expected
    unless (mi_hsc_src interface == HsSrcFile)
      (throwIO (InterfacePhaseHomeConflict key (PhaseHomeSourceKindMismatch RetainInstalledHomes (mi_hsc_src interface))))
    unless (moduleUnit (mi_module interface) == homeUnitAsUnit (hsc_home_unit environment))
      (throwIO (ExactContextContainsForeignHome (mi_module interface)))
    present <- maybe (throwIO (InterfaceHydratedHomeMissing key)) pure
      (lookupHpt (hsc_HPT environment) (moduleName (mi_module interface)))
    unless (mi_module (hm_iface present) == mi_module interface
        && mi_hsc_src (hm_iface present) == mi_hsc_src interface
        && mi_iface_hash (mi_final_exts (hm_iface present)) == mi_iface_hash (mi_final_exts interface))
      (throwIO (InterfacePhaseHomeConflict key (PhaseHomeMetadataMismatch RetainInstalledHomes
        (phaseHomeMetadata expected) (phaseHomeMetadata present))))
    checkInstalledInterfaceAllocation RetainInstalledHomes key owner present
    pure (artifact,HydratedSelectedHome present)) rows
  pure HydratedExactInterfaces
    { heiEnvironment = environment
    , heiClosure = closure
    , heiPhaseHomes = homes
    }

-- Make constructs a phase environment. Borrowing the same selected owner
-- restores its actual HMI knots after checking the phase's issuer and any
-- existing same-owner entries; equal fingerprints cannot replace those knots.
restoreHydratedInterfaceEnvironment :: HydratedExactInterfaces -> HscEnv -> IO HydratedExactInterfaces
restoreHydratedInterfaceEnvironment previous@HydratedExactInterfaces {heiEnvironment=original,heiClosure=inputs,heiPhaseHomes=selectedHomes} phase = do
  let homes = hydratedExactInterfaces previous
  unless (nameCacheIdentity (hsc_NC original)
      == nameCacheIdentity (hsc_NC phase))
    (throwIO InterfaceNameCacheMismatch)
  forM_ homes $ \(_,home) -> forM_ (lookupHpt (hsc_HPT phase) (moduleName (mi_module (hm_iface home)))) $ \present ->
    unless (mi_module (hm_iface present) == mi_module (hm_iface home)
        && mi_hsc_src (hm_iface present) == mi_hsc_src (hm_iface home)
        && mi_iface_hash (mi_final_exts (hm_iface present)) == mi_iface_hash (mi_final_exts (hm_iface home)))
      (throwIO (InterfacePhaseHomeConflict
        (unitString (moduleUnit (mi_module (hm_iface home))),moduleNameString (moduleName (mi_module (hm_iface home))))
        (PhaseHomeMetadataMismatch RestoreHydratedEnvironment (phaseHomeMetadata home) (phaseHomeMetadata present))))
  let restored = hscUpdateHPT_lazy (\table -> foldr
        (\(_,home) current -> addToHpt current (moduleName (mi_module (hm_iface home))) home) table homes) phase
  pure HydratedExactInterfaces {heiEnvironment=restored,heiClosure=inputs,heiPhaseHomes=selectedHomes}

selectedHydratedHome :: (String,String) -> HydratedExactInterfaces
  -> Either InterfaceInputFailure HomeModInfo
selectedHydratedHome key HydratedExactInterfaces {heiPhaseHomes=homes} =
  case Map.lookup key homes of
    Just (_,HydratedSelectedHome selected) -> Right selected
    Just (_,HydratedBootShadowed _) -> Left (InterfacePhaseHomeConflict key (PhaseHomeBootConflict SelectHydratedHome))
    Nothing -> Left (InterfaceHydratedHomeMissing key)

hydratedInterfaceProduct :: HydratedExactInterfaces -> ExactIfaceArtifact
  -> Either String (VerifiedExactInterface,HomeModInfo)
hydratedInterfaceProduct owner@HydratedExactInterfaces {heiClosure=closure} artifact = do
  let inputs@(CapturedInterfaceInputs captured) = closureSelectionInputs closure
      key = (exactUnit artifact,exactModule artifact)
  if checkedValueOwner artifact
    then do _ <- selectVerifiedValueInterfaces inputs [artifact]; pure ()
    else do _ <- selectVerifiedExactInterfaceProducts inputs [artifact]; pure ()
  (verified,_) <- maybe (Left "hydrated selection lacks its captured interface") Right
    (Map.lookup key captured)
  home <- either (Left . show) Right (selectedHydratedHome key owner)
  pure (verified,home)

-- Typechecking original compiler interfaces is shared by exact hydration and
-- producer semantic checks. This issues GHC details, not admitted authority.
hydrateOriginalInterfaces :: HscEnv -> [ModIface] -> IO HscEnv
hydrateOriginalInterfaces env loaded =
  hydrateOriginalInterfacesWithReuse env [(iface,ReuseMatchingDetails) | iface <- loaded]

data InterfaceDetailsReuse = ReuseMatchingDetails | FreshInterfaceDetails
  deriving Eq

-- The phase selector can require a new details knot for a matching unlisted
-- interface. Keep its validated incoming code while tying that knot in the
-- selected dependency environment. Generic callers retain their reuse policy.
hydrateOriginalInterfacesWithReuse :: HscEnv -> [(ModIface,InterfaceDetailsReuse)] -> IO HscEnv
hydrateOriginalInterfacesWithReuse env loaded = do
  timing <- readTimingEnabled
  timeDetailPhase timing "exact_scope" "hydrate" $ do
    case pending of
      [] -> pure env
      _ -> do
        details <- fixIO $ \recursiveDetails -> do
          let knotted = withDetails recursiveDetails
          forM pending $ \(iface,_) ->
            initIfaceCheck (text "tidepool exact hydration") knotted (typecheckIface iface)
        emitCount timing "exact_scope.typechecked_interfaces" (toInteger (length pending))
        pure (withDetails details)
  where
    pending = [(iface,reuse) | (iface,reuse) <- loaded
      , reuse == FreshInterfaceDetails || not (alreadyHydrated iface)]
    alreadyHydrated iface = case lookupHpt (hsc_HPT env) (moduleName (mi_module iface)) of
      -- Thin value interfaces have no content fingerprint. Their verified
      -- captured object must be installed; an older zero-fingerprint HMI
      -- cannot supply its details or the completed import's allocation witness.
      Just home -> mi_iface_hash (mi_final_exts iface) /= fingerprint0
        && mi_module (hm_iface home) == mi_module iface
        && mi_iface_hash (mi_final_exts (hm_iface home)) == mi_iface_hash (mi_final_exts iface)
      Nothing -> False
    withDetails details = hscUpdateHPT_lazy (\hpt -> foldr
      (\((iface,reuse),detail) table -> addToHpt table (moduleName (mi_module iface))
        (HomeModInfo iface detail (case reuse of
          ReuseMatchingDetails -> emptyHomeModInfoLinkable
          FreshInterfaceDetails -> maybe emptyHomeModInfoLinkable hm_linkable
            (lookupHpt (hsc_HPT env) (moduleName (mi_module iface))))))
      hpt (zipDetails pending details)) env
    -- The loaded interface spine is available before fixIO returns. Ordinary
    -- zip would demand the recursive detail spine while building the HPT;
    -- sharing a deferred head/tail split keeps the knot lazy and traversal linear.
    zipDetails [] _ = []
    zipDetails (iface : rest) remaining =
      let ~(detail, tailDetails) = splitDetails remaining
      in (iface, detail) : zipDetails rest tailDetails
    splitDetails (detail : rest) = (detail, rest)
    splitDetails [] = error "exact hydration detail arity mismatch"

-- A source-less interface borrows original dfun/axiom Names. GHC unions
-- reachable HMI tables, so two lexical views can otherwise insert the same
-- original instance twice. Select each identity once in this target's temporary
-- environment, never in the retained interfaces or the complete consistency
-- closure. Authenticated joins copy these records from their original owners;
-- equal Names therefore carry the same original instance metadata.
exactHomeInstancesFor :: ModSummary -> HscEnv -> HscEnv
exactHomeInstancesFor summary env = hscUpdateHPT_lazy install env
  where
    (_, projected) = projectHomeInstances summary env
    install table = foldr (\hmi hpt -> addToHpt hpt (moduleName (mi_module (hm_iface hmi))) hmi) table projected

-- Re-exports may expose only some instances of an original module. Retain
-- the defining names, grouped by module, from the same selection GHC sees.
type HomeInstanceInventory = [(Module, [String], [String])]

homeInstanceInventory :: ModSummary -> HscEnv -> HomeInstanceInventory
homeInstanceInventory summary env =
  [(owner, Set.toAscList dfuns, Set.toAscList axioms)
  | (_, (owner,dfuns,axioms)) <- Map.toAscList grouped]
  where
    ((classes, families), _) = projectHomeInstances summary env
    grouped = Map.fromListWith combine
      [((unitString (moduleUnit owner), moduleNameString (moduleName owner)),
        (owner,if isClass then member else Set.empty,if isClass then Set.empty else member))
      | (isClass,names) <- [(True,classes),(False,families)], name <- Set.toList names
      , let owner = nameModule name
      , let member = Set.singleton (occNameString (nameOccName name))]
    combine (owner,a,b) (_,c,d) = (owner, Set.union a c, Set.union b d)

projectHomeInstances :: ModSummary -> HscEnv -> ((Set.Set Name, Set.Set Name), [HomeModInfo])
projectHomeInstances summary env = mapAccumL project (Set.empty, Set.empty) active
  where
    reachable = hptSomeThingsBelowUs (\hmi -> [hmi]) True env
      (homeUnitId (hsc_home_unit env))
      (GWIB (moduleName (ms_mod summary)) (if ms_hsc_src summary == HsBootFile then IsBoot else NotBoot))
    active = filter ((== homeUnitAsUnit (hsc_home_unit env)) . moduleUnit . mi_module . hm_iface) reachable
    project (classes, families) hmi =
      let details = hm_details hmi
          (classes', instances) = unique is_dfun_name classes (instEnvElts (md_insts details))
          (families', equations) = unique (coAxiomName . fi_axiom) families (md_fam_insts details)
       in ((classes', families'), hmi { hm_details = details
            { md_insts = mkInstEnv instances, md_fam_insts = equations } })
    unique key seen values =
      let step retained value
            | key value `Set.member` retained = (retained, Nothing)
            | otherwise = (Set.insert (key value) retained, Just value)
          (final, chosen) = mapAccumL step seen values
       in (final, [value | Just value <- chosen])

-- The facade typecheck path restores its exact HPT on both SourceError and
-- asynchronous cancellation; the diagnostics path borrows the same projection
-- directly without changing its caller's Session.
withExactHomeInstances :: ModSummary -> Ghc a -> Ghc a
withExactHomeInstances summary action = reifyGhc $ \session -> bracket
  (reflectGhc getSession session)
  (\original -> reflectGhc (do
    current <- getSession
    setSession ((hscUpdateHPT_lazy (const (hsc_HPT original)) current)
      { hsc_plugins = hsc_plugins original })) session)
  (\original -> reflectGhc (setSession (exactHomeInstancesFor summary original) >> action) session)

previewOrphanPluginMarker :: String
previewOrphanPluginMarker = "tidepool-original-preview-orphans"

-- The callback belongs to one verified target and is replaced on every graph
-- installation. Resetting a transaction removes it, including after failure.
withoutPreviewOrphanPlugin :: HscEnv -> HscEnv
withoutPreviewOrphanPlugin env = env
  { hsc_plugins = plugins { staticPlugins = filter retained (staticPlugins plugins) } }
  where
    plugins = hsc_plugins env
    retained plugin = paArguments (spPlugin plugin) /= [previewOrphanPluginMarker]

withOriginalPreviewOrphans :: [OriginalPreviewOrphans] -> HscEnv -> HscEnv
withOriginalPreviewOrphans scopes original = env
  { hsc_plugins = plugins { staticPlugins = map scopedPlugin scopes ++ staticPlugins plugins } }
  where
    env = withoutPreviewOrphanPlugin original
    plugins = hsc_plugins env
    scopedPlugin (OriginalPreviewOrphans target fingerprint orphans familyScope) = StaticPlugin
      { spPlugin = PluginWithArgs
          { paPlugin = defaultPlugin
              { renamedResultAction = \_ environment declarations ->
                  if tcg_mod environment /= target then pure (environment,declarations) else do
                    current <- getTopEnv
                    unless (any (\case
                        ModuleNode _ summary -> ms_mod summary == target && ms_hs_hash summary == fingerprint
                        _ -> False) (mgModSummaries' (hsc_mod_graph current)))
                      (liftIO (fail "activation preview orphan callback target fingerprint changed"))
                    let imports = tcg_imports environment
                    (families,local) <- case familyScope of
                      ImportedFamilies -> pure (imp_finsts imports, tcg_fam_inst_env environment)
                      PrivateFamilies owners -> do
                        -- The generated executable has no interface to load
                        -- its package dependencies. Resolve them through this
                        -- compiler's pinned package environment.
                        liftIO $ forM_ (Set.toList (Set.fromList (orphans ++ owners))) $ \owner ->
                          unless (isHomeUnit (hsc_home_unit current) (moduleUnit owner)) $ do
                            loaded <- initIfaceLoad current
                              (loadInterface (text "activation preview instance witness") owner ImportBySystem)
                            case loaded of
                              MErr.Succeeded iface | mi_module iface == owner -> pure ()
                              _ -> fail "activation preview package witness is unavailable"
                        packages <- liftIO (hscEPS current)
                        let imported = Set.fromList (imp_finsts imports)
                            added = Set.difference (Set.fromList owners) imported
                            visible = importedOrphanFamilies packages (Set.toAscList added)
                            selected = extendFamInstEnvList (tcg_fam_inst_env environment) visible
                        selected `seq` pure (Set.toAscList (Set.union imported added), selected)
                    let restored = environment { tcg_fam_inst_env = local, tcg_imports = imports
                          { imp_orphs = Set.toAscList (Set.fromList (orphans ++ imp_orphs imports))
                          , imp_finsts = families } }
                    pure (restored,declarations)
              , pluginRecompile = \_ -> pure (MaybeRecompile
                  (fingerprintString ("original-preview-orphans-v2:"
                    ++ show (fingerprint,map moduleKey (target:orphans),familyKeys))))
              }
          , paArguments = [previewOrphanPluginMarker]
          }
      , spInitialised = True
      }
      where
        familyKeys = case familyScope of
          ImportedFamilies -> Nothing
          PrivateFamilies owners -> Just (map moduleKey owners)
    moduleKey owner = (unitString (moduleUnit owner),moduleNameString (moduleName owner))

-- A lexical interface contributes its chosen instance/family environment to
-- GHC's graph traversal. Implementation-only HMIs remain installed but never
-- appear in this graph; their original Names can still resolve through HPT.
-- The caller supplies virtual-to-virtual edges, never implementation edges.
projectExactLexicalGraph
  :: ModuleGraph -> [(ExactIfaceArtifact, [(String,String)])]
  -> CheckedValueImportAuthority -> GeneratedScaffoldImportAuthority -> HscEnv
  -> Either String (HscEnv,[(ExactIfaceArtifact,[(String,String)])])
projectExactLexicalGraph sourceGraph lexical (CheckedValueImportAuthority checkedValues)
    authority@(GeneratedScaffoldImportAuthority _ scaffoldGraph instanceEdges orphanScopes) env
  | not (null conflictingRows) = (Left "checked template graph conflicts with current exact lexical graph")
  | Set.size lexicalModuleNames /= length lexical = (Left "duplicate virtual lexical owner")
  | Set.size virtualModuleNames /= length virtualRows = (Left "duplicate virtual graph module name")
  | any (\(artifact, _) -> exactUnit artifact /= unitString home) virtualRows =
      (Left "virtual graph owner is outside active home unit")
  | any (\(_, deps) -> any (`Set.notMember` virtualOwners) deps) virtualRows =
      (Left "virtual lexical edge leaves admitted graph")
  | any (\(_,_,deps) -> any (`Set.notMember` virtualOwners) deps) instanceEdges =
      (Left "activation preview instance edge leaves admitted graph")
  | any (\(target,fingerprint,_) -> length [() | ModuleNode _ summary <- mgModSummaries' sourceGraph
      , ms_mod summary == target && ms_hs_hash summary == fingerprint] /= 1) instanceEdges =
      (Left "activation preview instance target differs from its protected recipe")
  | any (\(OriginalPreviewOrphans target fingerprint _ _) ->
      not (any (\(owner,seal,_) -> owner == target && seal == fingerprint) instanceEdges)) orphanScopes =
      (Left "activation preview orphan scope differs from its protected instance target")
  | any (\node -> case node of
      ModuleNode _ summary -> keyOf summary `Set.member` Set.union virtualOwners checkedValues
      _ -> False) (mgModSummaries' sourceGraph) =
      (Left "virtual lexical owner collides with source graph")
  | any (\(artifact, _) -> case lookupHpt (hsc_HPT env)
        (mkModuleName (exactModule artifact)) of
      Nothing -> True
      Just hmi -> mi_module (hm_iface hmi) /=
        mkModule (stringToUnit (exactUnit artifact))
          (mkModuleName (exactModule artifact))) virtualRows =
      (Left "virtual lexical interface missing from exact HPT")
  | not (null unadmittedHomeEdges) =
      (Left ("source graph imports unadmitted home implementation: "
        ++ show unadmittedHomeEdges))
  | otherwise = Right ((withOriginalPreviewOrphans orphanScopes env)
      {hsc_mod_graph=mkModuleGraph (sourceNodes ++ virtualNodes)},virtualRows)
  where
    keyOfArtifact artifact = (exactUnit artifact,exactModule artifact)
    graphRows = lexical ++ scaffoldGraph
    rowGroups = Map.fromListWith (++) [(keyOfArtifact artifact,[(artifact,deps)]) | (artifact,deps) <- graphRows]
    conflictingRows = [owner | (owner,first:rest) <- Map.toList rowGroups, any (/= first) rest]
    virtualRows = Map.elems (Map.fromList [(keyOfArtifact artifact,(artifact,deps)) | (artifact,deps) <- graphRows])
    lexicalModuleNames = Set.fromList [exactModule artifact | (artifact, _) <- lexical]
    virtualModuleNames = Set.fromList [exactModule artifact | (artifact, _) <- virtualRows]
    virtualOwners = Set.fromList (map (keyOfArtifact . fst) virtualRows)
    -- Graph validation includes protected template dependencies. General authored
    -- import permission still belongs only to the current lexical selection.
    owners = Set.fromList
      [(exactUnit artifact, exactModule artifact) | (artifact, _) <- lexical]
    home = homeUnitId (hsc_home_unit env)
    known = Set.union (Set.union owners checkedValues) (Set.fromList
      [keyOf summary | ModuleNode _ summary <- mgModSummaries' sourceGraph])
    -- Downsweep intentionally excludes admitted exact owners. It may therefore
    -- omit the corresponding edge; textual imports still cannot expose an
    -- implementation-only HPT entry outside the selected lexical graph.
    unadmittedHomeEdges =
      [(keyOf summary, requested)
      | ModuleNode edges summary <- sourceNodes
      , requested <- Set.toAscList (Set.fromList
          ([owner | edge <- edges, Just owner <- [missing summary edge]]
           ++ [owner | imported <- ms_textual_imps summary ++ ms_srcimps summary
              , Just owner <- [hiddenImport summary imported]]))]
    permitted summary requested qualifier imported = permitsGeneratedScaffoldImport
      authority summary requested (qualifier,imported)
    hiddenImport summary (qualifier, imported) =
      let name = unLoc imported
          local = case qualifier of
            NoPkgQual -> True
            ThisPkg unit -> unit == home
            OtherPkg _ -> False
      in if not local then Nothing else case lookupHpt (hsc_HPT env) name of
        Nothing -> Nothing
        Just hmi ->
          let owner = (unitString (moduleUnit (mi_module (hm_iface hmi))), moduleNameString name)
          in if owner `Set.member` known || permitted summary owner qualifier imported then Nothing else Just owner
    missing summary (NodeKey_Module (ModNodeKeyWithUid (GWIB name _) unit))
      | unit == home, (unitString unit, moduleNameString name) `Set.notMember` known =
          let requested = (unitString unit,moduleNameString name) in
          if any (\(qualifier, imported) -> unLoc imported == name && permitted summary requested qualifier imported)
              (ms_textual_imps summary) then Nothing else Just requested
    missing _ _ = Nothing
    keyOf summary =
      (unitString (moduleUnit (ms_mod summary)), moduleNameString (moduleName (ms_mod summary)))
    nodeKey (_, moduleName') = NodeKey_Module
      (ModNodeKeyWithUid (GWIB (mkModuleName moduleName') NotBoot) home)
    sourceNodes = [case node of
      ModuleNode edges summary ->
        let imports =
              [ (unitString home, moduleNameString (unLoc imported))
              | (qualifier, imported) <- ms_textual_imps summary
              , case qualifier of
                  NoPkgQual -> True
                  ThisPkg unit -> unit == home
                  OtherPkg _ -> False
              ]
            added = [nodeKey owner | owner <- imports, owner `Set.member` owners]
              ++ [nodeKey owner | (qualifier,name) <- ms_textual_imps summary
                  , let owner = (unitString home,moduleNameString (unLoc name))
                  , permitted summary owner qualifier name]
              ++ [nodeKey owner | (target,fingerprint,roots) <- instanceEdges
                  , ms_mod summary == target && ms_hs_hash summary == fingerprint
                  , owner <- roots]
        in ModuleNode (Set.toList (Set.fromList (edges ++ added))) summary
      other -> other
      | node <- mgModSummaries' sourceGraph]
    virtualNodes =
      [ModuleNode (map nodeKey deps) (exactInterfaceSummary env artifact) | (artifact,deps) <- virtualRows]

-- GHC downsweep indexes every retained summary by its source path. Exact
-- lexical/linker nodes have no source and belong only to their admitted graph.
-- CPP summaries also need fresh preprocessing to observe changed includes.
depanalSourceModules :: [ModuleName] -> Ghc ModuleGraph
depanalSourceModules excluded = do
  env <- getSession
  let sourceSummary (ModuleNode _ summary) =
        isJust (ml_hs_file (ms_location summary))
          && not (xopt LangExt.Cpp (ms_hspp_opts summary))
      sourceSummary _ = True
  setSession env {hsc_mod_graph = mkModuleGraph
    (filter sourceSummary (mgModSummaries' (hsc_mod_graph env)))}
  depanal excluded False

-- This node describes admitted interface dependencies for scope/linker graphs.
-- It is not a source summary and must never be sent through GHC make.
exactInterfaceSummary :: HscEnv -> ExactIfaceArtifact -> ModSummary
exactInterfaceSummary env artifact = ModSummary
  { ms_mod = mkModule (stringToUnit (exactUnit artifact))
      (mkModuleName (exactModule artifact))
  , ms_hsc_src = HsSrcFile
  , ms_location = location
  , ms_hs_hash = fingerprintByteString BS.empty
  , ms_obj_date = Nothing
  , ms_dyn_obj_date = Nothing
  , ms_iface_date = Nothing
  , ms_hie_date = Nothing
  , ms_srcimps = []
  , ms_textual_imps = []
  , ms_ghc_prim_import = False
  , ms_parsed_mod = Nothing
  , ms_hspp_file = exactPath artifact
  , ms_hspp_opts = hsc_dflags env
  , ms_hspp_buf = Nothing
  }
  where location = ModLocation
          { ml_hs_file = Nothing
          , ml_hi_file = exactPath artifact
          , ml_dyn_hi_file = exactPath artifact
          , ml_obj_file = exactPath artifact
          , ml_dyn_obj_file = exactPath artifact
          , ml_hie_file = exactPath artifact
          }

hexBytes :: BS.ByteString -> String
hexBytes = concatMap (\byte -> let s = showHex byte "" in replicate (2 - length s) '0' ++ s)
  . BS.unpack
