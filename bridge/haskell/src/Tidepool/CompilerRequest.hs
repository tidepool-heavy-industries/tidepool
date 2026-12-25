{-# LANGUAGE GADTs #-}
{-# LANGUAGE RankNTypes #-}

-- | Request orchestration owns normalized admission and the executor allowance.
-- Completed preparation retains its actual recovery references and local worklist;
-- later compiles and helper operations cannot replace either.
module Tidepool.CompilerRequest
  ( BoundCompilerRequest, withBoundCompilerRequest, withBoundCompilerRequestWithNativeDemand, boundWorkerRequest
  , boundAdmittedOperation, boundTurnTemplates, boundRequestExactScope, boundParserFlags
  , CheckedCompilation, CheckedCompilationTarget(..), compileCheckedRequest, checkedCompilationWarnings
  , satisfiesCheckedActivationConstraint, compilePreparedRequest, PreparedCompilationTarget(..)
  , inspectCheckedCompilation, extractBoundDeclarationBinders
  , withBoundExactInterfaceTransaction
  , runBoundWorldQuery, runBoundWorldCellPlan, boundWorldCellPreparation, commitPreparedWorldDependencies
  , prepareWorldCell
  , writePreparedArtifacts, YieldSiteDelivery(..)
  , PreparedCompilation, preparedCompilationWorldInputs, preparedCompilationWarnings, preparedCompilationPhasePreparationWork
  , preparedCompilationBindingCount, preparedCompilationAuxiliaryRoots
  , PreparedCompilationInterfaces, newPreparedCompilationInterfaceArtifacts
  , PreparedActivationWitness, sealPreparedActivationPreviewWitness, validatePreparedCompilationInputs
  , writePreparedCompilationSidecars, writePreparedRequestProducts, writePreparedPortableOutputs
  , PreparedOutputReceipt, finishPreparedSourceOutput, finishPreparedTurnOutput, finishPreparedActivationOutput
  , PreparedCompilationBindings, prepareCompilationSessionBindings, compilationBindingRepresentations, writeCompilationSessionBindings
  , PreparedCompilationProductContext
  , PreparedArtifact(..), PreparedArtifactOutput(..), PreparedOutputIntent(..), preparedOutputIntent, prepareArtifacts, prepareArtifactsWithIntent
  , prepareArtifactsWithProjection, PreviewOriginalDependenciesUnavailable, requirePreviewProjection
  ) where

import Control.Exception (Exception, evaluate, throwIO, fromException)
import Control.Monad ( foldM, forM, forM_, unless, when)
import Data.IORef (newIORef, readIORef, writeIORef, modifyIORef')
import qualified Data.Map.Strict as Map
import qualified Data.Set as Set
import Data.Maybe (isJust, isNothing, mapMaybe)
import Data.Word (Word64)
import Data.Unique (Unique, newUnique)
import qualified Data.ByteString as BS
import qualified Data.Text as T
import qualified Data.Text.Encoding as TE
import GHC.Tc.Types (tcg_mod)
import GHC.Unit.Module (moduleName, moduleNameString, moduleUnit)
import GHC.Unit.Types (unitString)
import System.IO (withBinaryFile, IOMode(WriteMode,ReadMode))
import GHC (Ghc)
import GHC.Conc (getNumCapabilities, setNumCapabilities)
import GHC.Driver.Session (DynFlags)
import Tidepool.GhcPipeline (PhasePreparationWork, pprPhasePreparationWork, pprNativeInputBasis, encodeWorldCellStageIdentity)
import Tidepool.CheckedAdmission (matchesInspectionAdmission)
import Tidepool.CompilerExecution
  ( CompilerExecutionGrant, CompilerExecutor, compilerExecutionGrant
  , withCompilerExecutor, sameCompilerExecutor, requireCompilerExecutorOpen )
import Tidepool.CompilerProducts
  ( writeCertifiedSegmentItemProductsWithInputs
  , CertifiedOriginalProducts, writeCertifiedProductsKeepingWithOriginals, newPreparedOriginalInterfaceArtifacts
  , CompletedWorldProducts, stageWorldProducts, pendingWorldNative, pendingWorldSourceReceipt, worldStageProductIdentity
  , completeWorldProducts
  , WorldStageInputs, exchangeWorldNativeDemand, bindWorldStageInputsWithNativeDemand, requireWorldStageInputs, withWorldStageBasis, worldStagePriorOriginals, withWorldStageBindings, withWorldStageCompilation, newPreparedWorldInterfaceArtifacts
  , stagedOriginalEntryOrdinal, stagedOriginalOutputFiles, stagedRowPackReference, publishStagedOriginalProducts
  , certifiedOriginalProducts, certifiedFinalizedArtifacts
  , stagedOriginalBinders, stagedOriginalReference, withWorldStageInputs
  , issueDeclarationPublicationRoots, declarationPublicationBinders, stagedDeclarationInputReferences
  , OriginalProductWorklist, observeOriginalProjectionWithRecovery, PreparedProductContext
  , prepareOriginalProductsForRoots, prepareOriginalProductsWithWorklist
  , prepareCompilerProjectionContext, requireOriginalExecutableGlobals, admitCurrentOriginalProducts, retainPreparedPackageTargets
  , CurrentOriginalInventory, preparedCurrentOriginalInventory, preparedProductInventory, currentOriginalBinders
  , currentNativeInventory, currentOriginalHomeIndex
  , currentOriginalGroupMetadata, lookupStageGroupMetadata )
import Tidepool.StageNativeInventory (TargetOutputRoots(..), TargetProjectionScope, targetProjectionScope, requiredAdmittedOriginalPackageDemand
  , inventoryOriginalBindings, inventoryOriginalBinders, NativeInventoryError(..)
  , OriginalDemandSeed(..), originalExternalPackageGlobals, emptyOriginalExternalDemand)
import Tidepool.DiagJson (Diag, InputRejection(..), SourceRejection(..))
import Tidepool.ExactHydration (ExactIfaceArtifact(..), ExactInterfaceOperations, OriginalInterfaceArtifacts, HomeInstanceInventory)
import Tidepool.ImportAdmission (compilationScope)
import Tidepool.ExactScope
import Tidepool.ExecutionSchema
  ( SymbolIdentity(..), WireProgram(..), SiteRow(..), ProjectedGroup(..), GlobalDecl(..) )
import qualified Tidepool.ExecutionSchema as Execution
import Tidepool.ExecutionEncode (encodeWireProgram, moduleProductInput)
import Tidepool.ExecutionProjection
  ( ProjectionContext(..), ProjectionError(..), prepareComponentProjectionWithReachability
  , PreparedCandidate, PreparedPackageProjection, projectSelectedCandidateWithHostBindings, candidateGlobals
  , finalizePreparedCandidate, preparedTopIdentities, preparedModuleProductOutcomes, omittedSiteRejection
  , preparedRootIdentity, PreparedPackageTarget, prepareHomeIndex, prepareHomeSelection, prepareTargetHomeSelection
  , homeSelectionContext, packageTargetDefinitions, packageTargetInterfaces, packageTargetImportedOwners
  , packageProjectionGlobals, packageProjectionDemandSeeds, attachPreparedPackageDemand
  , packageTargetProgram, packageTargetProgramBytes, packageTargetConstructors, packageTargetYieldSites
  , packageTargetCurrentHomeGroups, packageTargetPriorHomeImports )
import Tidepool.HostBindingAuthority (HostBindingRepresentation, hostBindingRepresentationJsonAuthority)
import Tidepool.ConstructorIdentity (IssuedConstructor)
import qualified Tidepool.EffectSchema
import Tidepool.CheckedCell (sealCheckedTypeWitness, CheckedSignature, captureCheckedSignature, encodeCheckedSignature
  , captureCheckedTypeWitness, encodeCheckedTypeWitness, validateOriginalInputTypeWitness)
import Tidepool.CertifiedProducts (resolvePackageGlobals)
import Tidepool.ModuleCandidates (ModuleCandidate(..), CandidateGroup(..))
import Tidepool.WorkerServer (NativeDemandExchange)
import Tidepool.DependencyPlan
import Tidepool.PreparedStg (PreparedModule, pmModule, pmYieldSites, pmIdentityResolver
  , capturePreparedPackageInterfaces, packagePreparationEnvironment)
import Tidepool.ArtifactBytes (ArtifactBytes, artifactSha256, artifactDigestBytes)
import Tidepool.PackageWitness (PackageImportEvidence(..), PackageImportRoot(..))
import Tidepool.PreparedRecovery
  ( RecoveryFailure, RecoveredClosure(..), newPreparedRecoveryWithDemandAndReuse
  , preparedRecoveryClosure, requirePreparedRecoveryPublication )
import Tidepool.Timing (CompilerTiming, CompilerTimingOwner(..), CompilerTimingPhase(..), CompilerWorkCount(..), withCompilerTiming, measureCompilerTimingPhase, countCompilerWork, readTimingEnabled, timePhase, timeDetailPhase)
import Tidepool.Logging (LogValue(..), compilerDiagnostic, logTrace, readLogger)
import Tidepool.ExtractRequest
import Tidepool.Introspection (InspectionWork, InspectionResult, runInspectionGhc)
import Tidepool.GhcPipeline
import Tidepool.HarnessSource (spliceHarnessProfilePragma)
import Tidepool.Session
  ( SessionScope, SessionModule(..), SessionModuleKind(..), Generation(..), sessionModuleString
  , preparedResumeTargetName, preparedApplyEntryTargetName, preparedApplyValueTargetName
  , scaffoldTargetName, preparedScaffoldTargetName, CapturedSessionInterface, capturedSessionInterface, capturedSessionInterfaceEvidence )
import Tidepool.TypedSegment
  ( TypedSegment, TypedItem, TypedSegmentPlan, TypedItemPlan(..), plannedItemGeneration, typedItemPlan, typedItemRoot
  , typedSegmentItems, typedSegmentPlanDigest, typedItemCaptures, typedCaptureIdentifier, typedCaptureType
  , typedItemObservation, typedObservationLift, typedObservationValueType, ObservationLift(..) )
import Tidepool.RequestCompletion (Completion, CleanupStage(CapabilitiesRestore), withCompletionRelease
  , PhaseSink, CompletionPhase(..), emitPhase, releaseWithPhase)

import qualified Crypto.Hash.SHA256 as SHA256
import Data.Char (digitToInt)
import Data.List (intercalate, stripPrefix)
import System.Directory (createDirectoryIfMissing, canonicalizePath, makeAbsolute)
import System.FilePath ((</>), addTrailingPathSeparator, makeRelative, isAbsolute, splitDirectories)
import Codec.CBOR.Encoding (Encoding, encodeBytes, encodeListLen, encodeString, encodeWord64, encodeBool, encodeInt, encodeNull)
import Codec.CBOR.Write (toStrictByteString)
import GHC.Types.Id (idName)
import GHC.Types.Name (nameOccName)
import GHC.Types.Name.Occurrence (occNameString)
import GHC.Driver.Env (hsc_dflags, hsc_home_unit)
import GHC.Unit.Home (isHomeUnit)
import GHC.Unit.Module (Module, mkModule, mkModuleName)
import GHC.Unit.Types (stringToUnit)
import GHC.Driver.Ppr (showSDoc)
import GHC.Utils.Outputable (ppr)
import Tidepool.Binders
  ( ExportItem, extractBindersNamedGhc, BoundBinder(..), CellSourcePlan(..), CellAnalysisItem(..), CellExpressionPlan(..), ExpressionLiftPlan(..)
  , preparedTypedSegmentPlan, preparedTypedSegmentSource, TurnOut(..), renderAskJson
  , StmtBinders(..), TurnKind(..) )
import Tidepool.CborEncode (encodeMetadata, encodeTurnOut, encodePrivateBind, encodeCellOut, encodeBoundBinder, encodeTypedSegmentPlan)
import Tidepool.ExecutionEncode (encodeSymbol)
import Tidepool.Metadata (metadataForConstructors)
import Tidepool.TypePolicy (nominalHeadsOfType)
import Tidepool.ExtractUtil (shaHex, trySynchronous)
import qualified Tidepool.WorldSources as WorldSources
import Tidepool.DependencyEvidence (validateDependencyEvidence, renderDependencyQualifier, writeDependencyEvidence)
import Tidepool.CompileInput (writeCompileInputProof)
import Tidepool.PlannedDeclaration
  ( plannedModule, plannedSource, plannedOriginalOwner, renderPlannedDeclarationInventory
  , PlannedDeclaration, PlannedDeclarationInventory, admitLocalNativeDeclaration )
import Tidepool.FinalizedModuleArtifacts
  ( finalizedLocalAdmissions, localFinalizedCore, localFinalizedInterface )
import Tidepool.SessionArtifacts
  ( PreparedSessionBindings, prepareSessionBindings, sessionBindingRepresentations, writeSessionBindings
  , prepareTypedSegmentSessionBindings, typedSegmentSessionEnvironment, typedSegmentSessionGlobals
  , typedSegmentSessionInterfaces, typedSegmentSessionRetainedGlobals, typedSegmentSessionBindingRepresentations
  , ResolvedTypedItemBindings, resolveTypedSegmentBindings
  , resolvedTypedItemOrdinal, resolvedTypedItemBinders, resolvedTypedItemInterface )

-- No caller-maintained compiler record updates: argument normalization, exact
-- admission and the one executor are bound before any mode consumes the request.
-- The admitted operation owns every field that admission already validated;
-- later stages add only their own produced settings.
data BoundCompilerRequest = BoundCompilerRequest CompilerScope RequestOptions AdmittedRequestOperation
  AdmittedCompilerOperation CompilerExecutionGrant CompilerExecutor (Maybe NativeDemandExchange)

-- One operation shape after shape admission and exact/held acquisition. A
-- World preparation retains its validated immutable plan; a failed acquisition
-- is a typed refusal, not an admitted operation with absent fields.
data AdmittedCompilerOperation
  = AdmittedExactOperation (Maybe ExactScope)
  | AdmittedHeldQueryOperation (Maybe HeldWorldQueryBinding) WorldQueryRequest
  | AdmittedCellPlanOperation WorldCellPlanRequest
  | AdmittedHeldCellPrepareOperation HeldWorldCellPreparation

data HeldWorldCellPreparation
  = HeldWorldCellRefused WorldCellPrepareRequest WorldCellRefusal
  | HeldWorldCellAdmitted HeldWorldCellAdmission

boundWorkerRequest :: BoundCompilerRequest -> RequestOptions
boundWorkerRequest (BoundCompilerRequest _ args _ _ _ _ _) = args

boundAdmittedOperation :: BoundCompilerRequest -> AdmittedRequestOperation
boundAdmittedOperation (BoundCompilerRequest _ _ operation _ _ _ _) = operation

boundTurnTemplates :: BoundCompilerRequest -> [(String, FilePath)]
boundTurnTemplates = admittedTurnTemplates . boundAdmittedOperation

boundRequestExactScope :: BoundCompilerRequest -> Maybe ExactScope
boundRequestExactScope (BoundCompilerRequest _ _ _ admitted _ _ _) = case admitted of
  AdmittedExactOperation exact -> exact
  _ -> Nothing

boundParserFlags :: BoundCompilerRequest -> DynFlags
boundParserFlags (BoundCompilerRequest scope _ _ _ _ _ _) = scopedParserFlags scope

withBoundCompilerRequest :: PhaseSink -> CompilerScope -> AdmittedWorkerRequest -> (BoundCompilerRequest -> IO a) -> IO (Completion a)
withBoundCompilerRequest sink compilerScope parsed =
  withBoundCompilerRequestWithNativeDemand sink Nothing compilerScope parsed

-- A shared RTS is sized once at boot. Individual grants can bound task
-- submission without changing the capabilities available to sibling tasks.
withBoundCompilerRequestWithNativeDemand :: PhaseSink -> Maybe NativeDemandExchange -> CompilerScope
  -> AdmittedWorkerRequest -> (BoundCompilerRequest -> IO a) -> IO (Completion a)
withBoundCompilerRequestWithNativeDemand sink native compilerScope parsed use = do
  case admittedRequestOperation parsed of
    AdmittedEnsureExactInputs _ -> fail "source-free exact input acquisition cannot enter compiler request binding"
    _ -> pure ()
  let options = admittedRequestOptions parsed
  grant <- either fail pure (compilerExecutionGrant (optionCompilerJobs options))
  let withCapabilities action = case scopedSessionMode compilerScope of
        ConcurrentSessions -> action
        SingleSession ->
          withCompletionRelease CapabilitiesRestore getNumCapabilities
            (releaseWithPhase sink CapabilitiesRestore . setNumCapabilities) $ \_previous ->
              setNumCapabilities (optionCompilerCapabilities options) >> action
  withCapabilities $
    withCompilerExecutor sink grant $ \executor -> do
      prepared <- if optionHarnessProfile options then spliceHarnessProfilePragma parsed else pure parsed
      let args = admittedRequestOptions prepared
          operation = admittedRequestOperation prepared
      exact <- forM (optionSessionArtifacts args) $ \manifest -> do
        scope <- scopedReadExactScope compilerScope manifest >>= either fail pure
        forM_ (scopeIncludePaths scope) $ \includes ->
          unless (optionIncludes args == includes)
            (throwIO SearchInputsChanged)
        case scopePurpose scope of
          NoCheckedPurpose -> pure ()
          ExactInspectionPurpose values _ -> requireInspection operation args values
          ExactReloadInspectionPurpose values _ -> requireInspection operation args values
          ExactActivationPreviewPurpose _ _ -> case operation of
            AdmittedActivationPreview _ -> pure ()
            _ -> throwIO CheckedPurposeMismatch
        pure scope
      admitted <- case operation of
        AdmittedWorldQuery question -> AdmittedHeldQueryOperation <$>
          scopedReadHeldWorld compilerScope (worldQueryIdentity question) (worldQueryRealization question)
          <*> pure question
        AdmittedWorldCellPlan question -> pure (AdmittedCellPlanOperation question)
        AdmittedWorldCellPrepare question -> do
          validation <- scopedValidateWorldCell compilerScope grant executor question
          let preparation = case validation of
                Left refusal -> HeldWorldCellRefused question refusal
                Right admission -> HeldWorldCellAdmitted admission
          pure (AdmittedHeldCellPrepareOperation preparation)
        _ -> pure (AdmittedExactOperation exact)
      emitPhase sink BodyStarted
      result <- use (BoundCompilerRequest compilerScope args operation admitted grant executor native)
      emitPhase sink BodyFinished
      pure result

  where
    requireInspection operation options values = case operation of
      AdmittedInspection inspection -> unless (matchesInspectionAdmission options inspection (map exactModule values))
        (throwIO CheckedPurposeMismatch)
      _ -> throwIO CheckedPurposeMismatch

compileBoundCompleted :: BoundCompilerRequest -> PipelineSelection result
  -> Set.Set SymbolIdentity -> CompilePurpose -> Maybe SessionScope -> FilePath
  -> IO (CompletedCompilerResult result)
compileBoundCompleted (BoundCompilerRequest scope args _ admitted grant executor _) selection retained purpose session path = do
  requireCompilerExecutorOpen executor
  normalizedPurpose <- either throwIO pure (normalizeCompilePurpose purpose)
  case admitted of
    AdmittedExactOperation exact -> scopedCompileCompleted scope (optionDirectory args)
      (WithCompilerExecution grant executor selection) retained
      (maybe normalizedPurpose (ExactScopeCompile normalizedPurpose) exact) session path
      (optionIncludes args) (optionBuildProductsDir args)
    AdmittedHeldQueryOperation _ _ -> throwIO CheckedPurposeMismatch
    AdmittedCellPlanOperation _ -> throwIO CheckedPurposeMismatch
    AdmittedHeldCellPrepareOperation _ -> throwIO CheckedPurposeMismatch

-- World source and purpose are issued by the admitted stage. The ordinary
-- request helper cannot supply substitutes for either through its raw inputs.
compileBoundWorldCompleted :: BoundCompilerRequest -> PipelineSelection result -> IO (CompletedCompilerResult result)
compileBoundWorldCompleted (BoundCompilerRequest scope _ _ admitted _ executor _) selection = do
  requireCompilerExecutorOpen executor
  case admitted of
    AdmittedHeldCellPrepareOperation (HeldWorldCellRefused _ refusal) -> throwIO refusal
    AdmittedHeldCellPrepareOperation (HeldWorldCellAdmitted admission) ->
      scopedCompileWorldCell scope admission selection Set.empty
    _ -> throwIO CheckedPurposeMismatch

-- Public request selections cannot install GHC callbacks or select a raw
-- prepared result. The issuing request remains paired with every checked value.
data CheckedCompilationTarget = CheckedCompilationEnvironment
  | CheckedCompilationEnvironmentProducts FilePath

data CheckedCompilation = CheckedCompilation BoundCompilerRequest Unique CheckedEnvironmentResult (IO ())

compileCheckedRequest :: BoundCompilerRequest -> CheckedCompilationTarget
  -> Set.Set SymbolIdentity -> CompilePurpose -> Maybe SessionScope -> FilePath -> IO CheckedCompilation
compileCheckedRequest request target retained purpose session path = do
  let selection = case target of
        CheckedCompilationEnvironment -> CheckedEnvironment
        CheckedCompilationEnvironmentProducts products -> CheckedEnvironmentProducts products
  completed <- compileBoundCompleted request selection retained purpose session path
  case boundAdmittedOperation request of
    AdmittedActivationPreview _ -> pure ()
    _ -> publishCompilerOnlyRecovery completed
  identity <- newUnique
  pure (CheckedCompilation request identity (completedCompilerResult completed) (completedCompilerGuard completed))

checkedCompilationWarnings :: CheckedCompilation -> [Diag]
checkedCompilationWarnings (CheckedCompilation _ _ checked _) = crWarnings checked

withCheckedCompilation :: CheckedCompilation -> (BoundCompilerRequest -> CheckedEnvironmentResult -> IO a) -> IO a
withCheckedCompilation (CheckedCompilation request@(BoundCompilerRequest _ _ _ _ _ executor _) _ checked guard) use = do
  guard
  requireCompilerExecutorOpen executor
  use request checked

satisfiesCheckedActivationConstraint :: CheckedCompilation -> IO Bool
satisfiesCheckedActivationConstraint completion = withCheckedCompilation completion $ \request checked -> do
  case boundAdmittedOperation request of
    AdmittedActivationPreview _ -> pure ()
    _ -> throwIO CheckedPurposeMismatch
  input <- either fail pure (activationPreviewInputType (crTargetTcGblEnv checked))
  satisfiesCapturedConstraint (crHscEnv checked) (crTargetTcGblEnv checked)
    "__tidepoolActivationConstraint" input

-- The constructor stays private. Retention does not grant executor use after its
-- bracket closes; projection checks operation entry, while submissions fence a
-- concurrent close. GHC's retained mutable package cells keep their existing owner.
-- | One completion route for a prepared compilation. The World route always
-- carries its issued input basis together with the single pending dependency
-- slot consumed by 'commitPreparedWorldDependencies'; there is no empty World
-- completion and no independent pending state.
data PreparedCompletion
  = PreparedOrdinaryCompletion PendingRecoveryPublication
  | PreparedWorldCompletion CompiledWorldStage (Maybe NativeDemandExchange)

data PreparedCompilation = PreparedCompilation
  { compilationIssuer :: BoundCompilerRequest
  , compilationIdentity :: Unique
  , compilationResult :: PreparedPipelineResult
  , compilationRecovery :: RecoveryWorkspace
  , compilationGuard :: IO ()
  , compilationWorklist :: Maybe OriginalProductWorklist
  , compilationCompletion :: PreparedCompletion
  , compilationOutputAuthority :: !PreparedOutputAuthority
  }

data PreparedCompilationTarget = PreparedCompilationStg
  | PreparedCompilationProducts (Maybe FilePath)

preparedRequestSelection :: PreparedCompilationTarget -> PipelineSelection PreparedPipelineResult
preparedRequestSelection PreparedCompilationStg = PreparedStg
preparedRequestSelection (PreparedCompilationProducts products) = PreparedProducts products

compilationExecutor :: PreparedCompilation -> CompilerExecutor
compilationExecutor completion = case compilationIssuer completion of
  BoundCompilerRequest _ _ _ _ _ executor _ -> executor

-- Opaque operation handles preserve the actual completion and output directory.
-- No public projection returns their compiler-backed interface reader.
data PreparedCompilationInterfaces = PreparedCompilationInterfaces PreparedCompilation FilePath OriginalInterfaceArtifacts

data PreparedCompilationBindings = PreparedCompilationBindings PreparedCompilation PreparedSessionBindings

data PreparedCompilationProductContext = PreparedCompilationProductContext Unique PreparedProductContext

data PreparedOutputAuthority
  = NativeOriginalAuthority !NativeProductProvenance
  | PortableAuthority

preparedCompilationOutputIntent :: PreparedCompilation -> PreparedOutputIntent
preparedCompilationOutputIntent completion = case compilationOutputAuthority completion of
  NativeOriginalAuthority _ -> NativeOriginals
  PortableAuthority -> PortableExecutable

preparedCompilationNativeProvenance :: PreparedCompilation -> IO NativeProductProvenance
preparedCompilationNativeProvenance completion = case compilationOutputAuthority completion of
  NativeOriginalAuthority provenance -> pure provenance
  PortableAuthority -> throwIO CheckedPurposeMismatch

acquirePreparedOutputAuthority :: BoundCompilerRequest -> IO PreparedOutputAuthority
acquirePreparedOutputAuthority request@(BoundCompilerRequest scope _ _ _ _ executor _) = do
  requireCompilerExecutorOpen executor
  case preparedOutputIntent request of
    PortableExecutable -> pure PortableAuthority
    NativeOriginals -> NativeOriginalAuthority <$> scopedNativeProductProvenance scope

preparedCompilationWarnings :: PreparedCompilation -> [Diag]
preparedCompilationWarnings = prWarningDiagnostics . pprPipelineResult . compilationResult

preparedCompilationBindingCount :: PreparedCompilation -> Int
preparedCompilationBindingCount = bindingGroupCount . prBindingFacts . pprPipelineResult . compilationResult

preparedCompilationAuxiliaryRoots :: PreparedCompilation -> [String]
preparedCompilationAuxiliaryRoots = standardAuxiliaryRoots . prBindingFacts . pprPipelineResult . compilationResult

preparedCompilationPhasePreparationWork :: PreparedCompilation -> PhasePreparationWork
preparedCompilationPhasePreparationWork = pprPhasePreparationWork . compilationResult

preparedCompilationWorldInputs :: PreparedCompilation -> Maybe WorldCellInputs
preparedCompilationWorldInputs completion = case compilationCompletion completion of
  PreparedOrdinaryCompletion _ -> Nothing
  PreparedWorldCompletion world _ -> Just (worldCompilerCompletionInputs (compiledWorldStageCompletion world))

preparedCompilationPlannedDeclaration :: PreparedCompilation -> Maybe (PlannedDeclaration,PlannedDeclarationInventory)
preparedCompilationPlannedDeclaration completion = case compilationCompletion completion of
  PreparedOrdinaryCompletion _ -> Nothing
  PreparedWorldCompletion world _ -> worldCompilerCompletionPlannedDeclaration (compiledWorldStageCompletion world)

withPreparedCompilation :: PreparedCompilation
  -> (PreparedPipelineResult -> RecoveryWorkspace -> CompilerExecutor -> Maybe OriginalProductWorklist -> IO a)
  -> IO a
withPreparedCompilation completion use = do
  compilationGuard completion
  let executor = compilationExecutor completion
  requireCompilerExecutorOpen executor
  use (compilationResult completion) (compilationRecovery completion) executor (compilationWorklist completion)

newPreparedCompilationInterfaceArtifacts :: PreparedCompilation -> FilePath -> IO PreparedCompilationInterfaces
newPreparedCompilationInterfaceArtifacts completion directory = withPreparedCompilation completion $ \prepared _ _ _ -> do
  interfaces <- newPreparedOriginalInterfaceArtifacts prepared directory
  pure (PreparedCompilationInterfaces completion directory interfaces)

prepareCompilationSessionBindings :: PreparedCompilation -> [String] -> IO PreparedCompilationBindings
prepareCompilationSessionBindings completion names = withPreparedCompilation completion $ \prepared _ _ _ ->
  PreparedCompilationBindings completion <$> prepareSessionBindings names (pprPipelineResult prepared)

compilationBindingRepresentations :: PreparedCompilationBindings -> [HostBindingRepresentation]
compilationBindingRepresentations (PreparedCompilationBindings _ bindings) = sessionBindingRepresentations bindings

writeCompilationSessionBindings :: PreparedCompilationBindings -> Word64 -> FilePath -> IO [BoundBinder]
writeCompilationSessionBindings (PreparedCompilationBindings completion bindings) generation root =
  withPreparedCompilation completion $ \prepared _ _ _ -> do
    unless (preparedCompilationOutputIntent completion == NativeOriginals) (throwIO CheckedPurposeMismatch)
    writeSessionBindings (prHscEnv (pprPipelineResult prepared)) generation root bindings

data PreparedActivationWitness = PreparedActivationWitness Unique BS.ByteString

sealPreparedActivationPreviewWitness :: PreparedCompilationInterfaces -> IO PreparedActivationWitness
sealPreparedActivationPreviewWitness (PreparedCompilationInterfaces completion _ interfaces) =
  withPreparedCompilation completion $ \prepared _ _ _ -> do
    let request = compilationIssuer completion
        result = pprPipelineResult prepared
    case boundAdmittedOperation request of
      AdmittedActivationPreview _ -> pure ()
      _ -> throwIO CheckedPurposeMismatch
    exact <- maybe (throwIO CheckedPurposeMismatch) pure (boundRequestExactScope request)
    admission <- maybe (throwIO CheckedPurposeMismatch) pure (scopeActivationPreview exact)
    input <- either fail pure (activationPreviewInputType (prTargetTcGblEnv result))
    witness <- captureCheckedTypeWitness (prHscEnv result) input
      >>= maybe (fail "activation preview input type has no complete canonical witness") pure
    sealed <- sealCheckedTypeWitness interfaces witness
      >>= maybe (fail "activation preview input lacks an original interface seal") pure
    either fail pure (validateOriginalInputTypeWitness (previewInputSignature admission) (previewInputWitness admission) sealed)
    encoded <- maybe (fail "activation preview witness is unsealed") pure (encodeCheckedTypeWitness sealed)
    pure (PreparedActivationWitness (compilationIdentity completion) (toStrictByteString encoded))

validatePreparedCompilationInputs :: PreparedCompilation -> IO ()
validatePreparedCompilationInputs completion = withPreparedCompilation completion $ \prepared _ _ _ -> do
  validateDependencyEvidence (preparedFreshDependencies prepared)
  -- Native writers validate exact inputs at publication. Preview also needs
  -- this check when its projection returns an unavailable observation.
  case boundAdmittedOperation (compilationIssuer completion) of
    AdmittedActivationPreview _ -> forM_ (boundRequestExactScope (compilationIssuer completion)) $ \exact ->
      revalidateExactScope (prHscEnv (pprPipelineResult prepared)) exact >>= either fail pure
    _ -> pure ()

-- Sidecars describe both native and portable artifacts. They select no native
-- publication authority; the completion supplies only their checked metadata.
writePreparedCompilationSidecars :: YieldSiteDelivery -> PreparedCompilationInterfaces -> [PreparedArtifact] -> IO [FilePath]
writePreparedCompilationSidecars delivery (PreparedCompilationInterfaces completion directory _) artifacts =
  withPreparedCompilation completion $ \prepared _ _ _ -> do
    let result = pprPipelineResult prepared
    writePreparedSidecars delivery directory (prBindingFacts result)
      (T.pack <$> prCapturedType result) (map T.pack (prWarnings result)) artifacts

-- Identity and intent checks precede the existing writer, which may materialize
-- package and finalization files before validating its terminal certificate.
writePreparedRequestProducts :: PreparedCompilationInterfaces -> Maybe PreparedCompilationProductContext
  -> [PreparedArtifact] -> IO (CertifiedOriginalProducts,PreparedOutputReceipt)
writePreparedRequestProducts (PreparedCompilationInterfaces completion directory interfaces) context artifacts =
  withPreparedCompilation completion $ \prepared _ _ _ -> do
    unless (preparedCompilationOutputIntent completion == NativeOriginals) (throwIO CheckedPurposeMismatch)
    when (not (null artifacts) && isNothing context) (throwIO CheckedPurposeMismatch)
    rawContext <- forM context $ \(PreparedCompilationProductContext identity products) -> do
      unless (identity == compilationIdentity completion) (throwIO CheckedPurposeMismatch)
      pure products
    claimed <- claimPreparedOutput completion
    let request = compilationIssuer completion
    products <- writeCertifiedProductsKeepingWithOriginals (optionIncludes (boundWorkerRequest request))
      interfaces directory prepared rawContext [(paTarget artifact, paProgram artifact) | artifact <- artifacts]
    writePreparedInputProof request directory prepared
    pure (products,PreparedOutputReceipt completion directory claimed)

writePreparedPortableOutputs :: PreparedCompilationInterfaces -> IO PreparedOutputReceipt
writePreparedPortableOutputs (PreparedCompilationInterfaces completion directory _) =
  withPreparedCompilation completion $ \prepared _ _ _ -> do
    unless (preparedCompilationOutputIntent completion == PortableExecutable) (throwIO CheckedPurposeMismatch)
    claimed <- claimPreparedOutput completion
    _ <- writeDependencyEvidence directory (preparedFreshDependencies prepared)
    writePreparedInputProof (compilationIssuer completion) directory prepared
    BS.writeFile (directory </> "portable-output.mode") "TPPORTABLEOUTPUT1\n"
    pure (PreparedOutputReceipt completion directory claimed)

-- Issued only after the actual writer has materialized its required products.
-- The operation claim precedes writer effects; each terminal claims again before
-- its own effects, so neither a failed writer nor a replay can publish recovery.
data PreparedOutputReceipt = PreparedOutputReceipt PreparedCompilation FilePath ClaimedRecoveryPublication

claimPreparedOutput :: PreparedCompilation -> IO ClaimedRecoveryPublication
claimPreparedOutput completion = case compilationCompletion completion of
  PreparedOrdinaryCompletion pending -> claimRecoveryPublication pending
  PreparedWorldCompletion _ _ -> throwIO CheckedPurposeMismatch

finishPreparedSourceOutput :: PreparedOutputReceipt -> IO ()
finishPreparedSourceOutput (PreparedOutputReceipt completion _ claimed) = do
  case boundAdmittedOperation (compilationIssuer completion) of
    AdmittedSource _ -> pure ()
    _ -> throwIO CheckedPurposeMismatch
  terminal <- claimRecoveryTerminal claimed
  validatePreparedCompilationInputs completion
  publishRecoveryPublication terminal

finishPreparedTurnOutput :: PreparedOutputReceipt -> TurnOut -> IO Int
finishPreparedTurnOutput (PreparedOutputReceipt completion _ claimed) turn = do
  request <- case boundAdmittedOperation (compilationIssuer completion) of
    AdmittedTurn request -> pure request
    _ -> throwIO CheckedPurposeMismatch
  terminal <- claimRecoveryTerminal claimed
  validatePreparedCompilationInputs completion
  let bytes = encodeTurnOut turn
  BS.writeFile (turnOutput request) bytes
  publishRecoveryPublication terminal
  pure (BS.length bytes)

finishPreparedActivationOutput :: PreparedOutputReceipt -> PreparedActivationWitness -> TurnOut -> Bool -> IO ()
finishPreparedActivationOutput (PreparedOutputReceipt completion directory claimed)
    (PreparedActivationWitness identity witness) turn rendered = do
  unless (identity == compilationIdentity completion) (throwIO CheckedPurposeMismatch)
  request <- case boundAdmittedOperation (compilationIssuer completion) of
    AdmittedActivationPreview request -> pure request
    _ -> throwIO CheckedPurposeMismatch
  exact <- maybe (throwIO CheckedPurposeMismatch) pure (boundRequestExactScope (compilationIssuer completion))
  admission <- maybe (throwIO CheckedPurposeMismatch) pure (scopeActivationPreview exact)
  source <- case turn of
    TExpr 0 [] source -> pure source
    _ -> throwIO CheckedPurposeMismatch
  terminal <- claimRecoveryTerminal claimed
  validatePreparedCompilationInputs completion
  template <- withBinaryFile (sourceInput (turnSourceRequest request)) ReadMode $ \handle ->
    BS.hGet handle ((32 * 1024 * 1024) + 1)
  unless (BS.length template <= 32 * 1024 * 1024 && shaHex template == previewTemplateSha256 admission)
    (throwIO CheckedPurposeMismatch)
  BS.writeFile (turnOutput request) (encodeTurnOut turn)
  let text = encodeString . T.pack
  BS.writeFile (directory </> "activation-preview.cbor") $ toStrictByteString
    (encodeListLen 7 <> text "TPEXACTACTIVATIONRENDERER1" <> text "1"
      <> text (scopeRequestSha256 exact) <> text (previewOriginalContextDigest admission)
      <> text (shaHex (TE.encodeUtf8 source)) <> encodeBytes witness
      <> text (if rendered then "rendered" else "opaque"))
  publishRecoveryPublication terminal

writePreparedInputProof :: BoundCompilerRequest -> FilePath -> PreparedPipelineResult -> IO ()
writePreparedInputProof request directory prepared =
  let args = boundWorkerRequest request
      sourceProofAllowed = case boundAdmittedOperation request of
        AdmittedActivationPreview _ -> False
        _ -> True
  in when (sourceProofAllowed && null (optionInjectVals args) && isNothing (optionSessionArtifacts args)
      && Map.null (optionRetainedGenerations args) && isNothing (preparedExactCompilation prepared)) $
    writeCompileInputProof directory (prHscEnv (pprPipelineResult prepared))
      (preparedFreshDependencies prepared) (pprPackageImports prepared)

-- World effects borrow the bound stage's own result, caches and executor.
-- The ordinary route has no predecessor or native exchange authority.
withPreparationInputs :: PreparedCompilation -> Maybe WorldStageInputs
  -> (PreparedPipelineResult -> RecoveryWorkspace -> CompilerExecutor -> Maybe OriginalProductWorklist -> IO a) -> IO a
withPreparationInputs completion (Just inputs) use = withPreparedCompilation completion $ \_ _ _ _ -> case compilationCompletion completion of
  PreparedWorldCompletion stage _ -> do
    requireWorldStageInputs stage inputs
    withWorldStageCompilation inputs (\prepared recovery executor -> use prepared recovery executor Nothing)
  _ -> throwIO CheckedPurposeMismatch
withPreparationInputs completion Nothing use = case compilationCompletion completion of
  PreparedOrdinaryCompletion _ -> withPreparedCompilation completion use
  _ -> throwIO CheckedPurposeMismatch

bindPreparedWorldInputs :: PreparedCompilation -> Maybe CompletedWorldProducts -> IO WorldStageInputs
bindPreparedWorldInputs completion prior = withPreparedCompilation completion $ \_ _ _ _ -> case compilationCompletion completion of
  PreparedWorldCompletion stage native -> do
    inputs <- bindWorldStageInputsWithNativeDemand stage prior native
    provenance <- preparedCompilationNativeProvenance completion
    withWorldStageBasis inputs $ \facts -> unless
      (nativeProductProducer provenance == worldInputsProducer facts
        && nativeProductProfile provenance == worldInputsProfile facts) (throwIO WorldCellCorrupt)
    pure inputs
  _ -> throwIO CheckedPurposeMismatch

-- Project the target against the same current inventory that issued the
-- products. A withdrawn root can still need a diagnostic preview.
data CompilationOriginals = CompilationOriginals
  { compilationProducts :: PreparedProductContext
  , compilationInventory :: CurrentOriginalInventory
  , compilationBinders :: Set.Set SymbolIdentity
  , compilationRootScope :: Either NativeInventoryError TargetProjectionScope
  }

-- Projection inputs may legitimately change entry/generation/host authority.
-- The actual compiler environment, cache references and worklist cannot change.
admitCompilationOriginals :: CompilerTiming -> PreparedCompilation -> Maybe WorldStageInputs
  -> OriginalInterfaceArtifacts -> FilePath -> ProjectionContext -> TargetOutputRoots
  -> IO CompilationOriginals
admitCompilationOriginals projectionTiming completion prior interfaces directory context roots =
  withPreparationInputs completion prior $ \prepared recovery executor worklist -> do
    unless (preparedCompilationOutputIntent completion == NativeOriginals) (throwIO CheckedPurposeMismatch)
    timing <- readTimingEnabled
    let exact = compilationScope <$> preparedExactCompilation prepared
        external = Set.unions
          [maybe Set.empty stagedOriginalBinders (prior >>= worldStagePriorOriginals)
          ,Map.keysSet (pprOriginalReferences prepared)
          ,Set.fromList ([binder | exactProduct <- maybe [] scopeAvailableOriginalProducts exact
              , group <- originalGroups exactProduct, binder <- originalBinders group]
            ++ [binder | candidate <- pprAcceptedCandidates prepared, group <- candidateGroups candidate
              , binder <- candidateGroupBinders group])]
    raw <- timePhase timing "prepared_original_demand" $
      prepareOriginals prepared recovery executor worklist prior context roots external
    products <- measureCompilerTimingPhase projectionTiming ProductCertification $
      admitCurrentOriginalProducts interfaces directory prepared (withWorldStageInputs prior raw)
    inventory <- maybe (fail "current original admission did not issue its inventory") pure
      (preparedCurrentOriginalInventory products)
    -- The inventory contains the surviving groups. Resolve rejected required
    -- roots while we still have their matching settlement, before preview
    -- recovery or declaration fallback can obscure the source diagnostic.
    let scope = targetProjectionScope (currentNativeInventory inventory) roots
    case scope of
      Left (TargetRootWithoutCurrentGroup identity)
        | Just refusal <- omittedSiteRejection (preparedProductInventory products) identity ->
            requireProjection (Left refusal)
      _ -> pure CompilationOriginals
        { compilationProducts = products
        , compilationInventory = inventory
        , compilationBinders = Set.union external (currentOriginalBinders inventory)
        , compilationRootScope = scope
        }

prepareOriginals :: PreparedPipelineResult -> RecoveryWorkspace -> CompilerExecutor
  -> Maybe OriginalProductWorklist -> Maybe WorldStageInputs -> ProjectionContext -> TargetOutputRoots -> Set.Set SymbolIdentity
  -> IO PreparedProductContext
prepareOriginals prepared recovery executor worklist prior context roots external = do
  let env = prHscEnv (pprPipelineResult prepared)
      exact = compilationScope <$> preparedExactCompilation prepared
      interfaces = pprProductInterfaces prepared
      modules = pprModules prepared
  case worklist of
    Just completed -> prepareOriginalProductsWithWorklist completed env exact interfaces context external modules
    Nothing -> prepareOriginalProductsForRoots (Just (roots,compilerPreviewSharing recovery)) (pprNativeInputBasis prepared) (Just (pprReuseContext prepared))
      (compilerPreparedBodies recovery) (Just (compilerOriginalProjections recovery)) executor
      prior
      env exact interfaces context external modules

compileWithWorklist :: BoundCompilerRequest -> PipelineSelection result
  -> Set.Set SymbolIdentity -> CompilePurpose -> Maybe SessionScope -> FilePath
  -> IO (CompletedCompilerResult result, Maybe OriginalProductWorklist)
compileWithWorklist request@(BoundCompilerRequest _ args _ _ _ executor _) selection retained purpose session path = do
  localWorklist <- newIORef Nothing
  let completion env interfaces owner exact inputs = do
        recovery <- maybe (fail "resident completion has no selected recovery context") pure (completionRecovery inputs)
        (observer,worklist) <- observeOriginalProjectionWithRecovery
          (compilerOriginalProjections recovery) (compilerPreparedBodies recovery) executor
          (optionRetainedGenerations args)
          [preparedResumeTargetName,preparedApplyEntryTargetName,preparedApplyValueTargetName] Nothing
          env interfaces owner exact inputs
        writeIORef localWorklist (Just worklist)
        pure observer
  completed <- compileBoundCompleted request (WithPreparedModuleCompletion completion selection)
    retained purpose session path
  worklist <- readIORef localWorklist
  pure (completed,worklist)

compilePreparedRequest :: BoundCompilerRequest -> PreparedCompilationTarget
  -> Set.Set SymbolIdentity -> CompilePurpose -> Maybe SessionScope -> FilePath -> IO PreparedCompilation
compilePreparedRequest request@(BoundCompilerRequest _ _ _ admitted _ _ _) target retained purpose session path = do
  let selection = preparedRequestSelection target
  authority <- acquirePreparedOutputAuthority request
  (completed,worklist) <- case (admitted,preparedOutputIntent request) of
    (AdmittedHeldCellPrepareOperation _,_) -> throwIO CheckedPurposeMismatch
    -- The observer starts a whole-product worklist before concrete output
    -- roots are known. Preview support belongs to the final executable.
    (_,NativeOriginals) | isNothing (boundRequestExactScope request >>= scopeActivationPreview) ->
      compileWithWorklist request selection retained purpose session path
    _ -> do
      completed <- compileBoundCompleted request selection retained purpose session path
      pure (completed,Nothing)
  route <- case target of
    PreparedCompilationStg -> PreparedOrdinaryCompletion <$> publishCompilerOnlyPreparation completed
    PreparedCompilationProducts _ -> preparedCompletionFor Nothing completed
  identity <- newUnique
  pure (PreparedCompilation request identity (completedCompilerResult completed) (completedCompilerRecovery completed)
    (completedCompilerGuard completed) worklist route authority)

compilePreparedWorldRequest :: BoundCompilerRequest -> PipelineSelection PreparedPipelineResult -> IO PreparedCompilation
compilePreparedWorldRequest request@(BoundCompilerRequest _ _ _ _ _ _ native) selection = do
  authority <- acquirePreparedOutputAuthority request
  completed <- compileBoundWorldCompleted request (maybe selection (\exchange -> WithCompilerDependencyExchange exchange selection) native)
  route <- preparedCompletionFor native completed
  identity <- newUnique
  pure (PreparedCompilation request identity (completedCompilerResult completed) (completedCompilerRecovery completed)
    (completedCompilerGuard completed) Nothing route authority)

compilePreparedWorldSegmentRequest :: BoundCompilerRequest -> PipelineSelection PreparedSegmentProductsResult
  -> IO (PreparedCompilation,TypedSegment)
compilePreparedWorldSegmentRequest request@(BoundCompilerRequest _ _ _ _ _ _ native) selection = do
  authority <- acquirePreparedOutputAuthority request
  completed <- compileBoundWorldCompleted request (maybe selection (\exchange -> WithCompilerDependencyExchange exchange selection) native)
  let result = completedCompilerResult completed
  route <- preparedCompletionFor native completed
  identity <- newUnique
  pure (PreparedCompilation request identity (preparedSegmentProducts result) (completedCompilerRecovery completed)
    (completedCompilerGuard completed) Nothing route authority,preparedSegmentCaptures result)

-- Production helpers expose their actual checked input or parsed source.
-- The generic Ghc runner stays private to this request owner.
inspectCheckedCompilation :: InspectionWork -> CheckedCompilation -> [InspectionRequest] -> IO [InspectionResult]
inspectCheckedCompilation work completion inspections = withCheckedCompilation completion $ \request checked -> do
  case boundAdmittedOperation request of
    AdmittedInspection _ -> pure ()
    _ -> throwIO CheckedPurposeMismatch
  runBoundGhc request $ runInspectionGhc work (crHscEnv checked)
    (crTargetTcGblEnv checked) (crTargetRdrEnv checked) (crInspectionProbes checked) inspections

extractBoundDeclarationBinders :: BoundCompilerRequest -> FilePath -> String -> IO [ExportItem]
extractBoundDeclarationBinders request path owner = do
  case boundAdmittedOperation request of
    AdmittedTurn _ -> pure ()
    _ -> throwIO CheckedPurposeMismatch
  runBoundGhc request (extractBindersNamedGhc path (optionIncludes (boundWorkerRequest request)) owner)

runBoundGhc :: BoundCompilerRequest -> Ghc a -> IO a
runBoundGhc (BoundCompilerRequest scope _ _ admitted _ executor _) operation = do
  requireCompilerExecutorOpen executor
  case admitted of AdmittedExactOperation _ -> pure (); _ -> throwIO CheckedPurposeMismatch
  scopedRunGhc scope operation

boundWorldCellPreparation :: BoundCompilerRequest -> IO (Either WorldCellRefusal HeldWorldCellAdmission)
boundWorldCellPreparation (BoundCompilerRequest _ _ _ admitted _ executor _) = do
  requireCompilerExecutorOpen executor
  case admitted of
    AdmittedHeldCellPrepareOperation (HeldWorldCellRefused _ refusal) -> pure (Left refusal)
    AdmittedHeldCellPrepareOperation (HeldWorldCellAdmitted admission) -> pure (Right admission)
    _ -> throwIO CheckedPurposeMismatch

-- Terminal output success reborrows the actual held owner. Pending completion
-- facts carry no source tree or usable compiler capability beyond scope END.
commitPreparedWorldDependencies :: BoundCompilerRequest -> PreparedCompilation -> IO ()
commitPreparedWorldDependencies (BoundCompilerRequest scope _ _ admitted _ executor _)
    completion = do
  compilationGuard completion
  let issuing = compilationExecutor completion
      route = compilationCompletion completion
  requireCompilerExecutorOpen issuing
  requireCompilerExecutorOpen executor
  unless (sameCompilerExecutor issuing executor) (throwIO CheckedPurposeMismatch)
  case admitted of
    AdmittedHeldCellPrepareOperation preparation -> case preparation of
      HeldWorldCellRefused _ refusal -> throwIO refusal
      HeldWorldCellAdmitted admission -> do
      -- The scope's pending owner validates preflight and consumes before any
      -- mutation. Request orchestration cannot reissue or restore that state.
        case route of
          PreparedOrdinaryCompletion _ -> throwIO CheckedPurposeMismatch
          PreparedWorldCompletion world _ -> scopedCommitWorldDependencies scope admission (worldCompilerCompletionDependencies (compiledWorldStageCompletion world))
    _ -> throwIO CheckedPurposeMismatch

preparedCompletionFor :: Maybe NativeDemandExchange -> CompletedCompilerResult result -> IO PreparedCompletion
preparedCompletionFor native completed = case completedCompilerWorldStage completed of
  Just stage -> pure (PreparedWorldCompletion stage native)
  Nothing -> case completedCompilerWorldCompletion completed of
    Nothing -> PreparedOrdinaryCompletion <$> maybe (throwIO CheckedPurposeMismatch) pure (completedCompilerPublication completed)
    Just _ -> throwIO CheckedPurposeMismatch

runBoundWorldCellPlan :: BoundCompilerRequest -> IO BS.ByteString
runBoundWorldCellPlan (BoundCompilerRequest scope _ _ admitted grant executor _) = do
  requireCompilerExecutorOpen executor
  case admitted of
    AdmittedCellPlanOperation question -> scopedPlanWorldCell scope grant executor question
    _ -> throwIO CheckedPurposeMismatch

runBoundWorldQuery :: BoundCompilerRequest -> IO BS.ByteString
runBoundWorldQuery (BoundCompilerRequest scope _ _ (AdmittedHeldQueryOperation world question) grant executor _) = do
  requireCompilerExecutorOpen executor
  scopedQueryWorld scope world grant executor question
runBoundWorldQuery _ = throwIO CheckedPurposeMismatch

withBoundExactInterfaceTransaction :: BoundCompilerRequest -> (ExactInterfaceOperations -> IO a) -> IO a
withBoundExactInterfaceTransaction (BoundCompilerRequest scope args _ admitted _ executor _) use = do
  requireCompilerExecutorOpen executor
  case admitted of AdmittedExactOperation _ -> pure (); _ -> throwIO CheckedPurposeMismatch
  withScopedExactInterfaceTransaction scope (optionIncludes args) use

data PreparedArtifact = PreparedArtifact
  { paTarget :: String
  , paProgram :: WireProgram
  , paBytes :: BS.ByteString
  , paConstructors :: [IssuedConstructor]
  , paYieldSites :: [Tidepool.EffectSchema.YieldSite]
  , paPackageTarget :: Maybe PreparedPackageTarget
  , paDependencyTerminals :: [DependencyTerminal]
  }

-- Both modes retain their own unfinished projection through demand closure.
data PendingTargetProjection
  = PortableCandidate PreparedCandidate
  | NativeProjection PreparedPackageProjection

data FinalProjection
  = NativeFinal !PreparedPackageTarget !(Map.Map Module ArtifactBytes) ![SymbolIdentity]
  | PortableFinal !WireProgram ![IssuedConstructor] ![SymbolIdentity]

-- Project before writing artifacts so the shared constructor
-- table includes exactly the GHC constructors admitted by prepared execution.
prepareArtifacts :: PreparedCompilationInterfaces
  -> [String] -> [String] -> Map.Map SymbolIdentity Word64 -> [HostBindingRepresentation]
  -> IO ([PreparedArtifact], Maybe PreparedCompilationProductContext)
prepareArtifacts = prepareArtifactsWithProjection requireProjection

data PreparedOutputIntent = NativeOriginals | PortableExecutable deriving (Eq)

data PreparedArtifactOutput
  = NativeOutputs [PreparedArtifact] PreparedCompilationProductContext
  | PortableOutputs [PreparedArtifact]

-- The request chooses its output contract before module completion observers
-- run. Portable compilation keeps the same checked pipeline and executor but
-- does not observe unrelated modules as native-original export products.
preparedOutputIntent :: BoundCompilerRequest -> PreparedOutputIntent
preparedOutputIntent request = case boundAdmittedOperation request of
  AdmittedSource source -> case sourceOutputKind (sourceProductOutput source) of
    ProducePortableExecutable -> PortableExecutable
    _ -> NativeOriginals
  _ -> NativeOriginals

prepareArtifactsWithIntent :: PreparedCompilationInterfaces
  -> [String] -> [String] -> Map.Map SymbolIdentity Word64 -> [HostBindingRepresentation]
  -> IO PreparedArtifactOutput
prepareArtifactsWithIntent interfaces@(PreparedCompilationInterfaces completion _ _) targets auxiliary retained hostBindings = do
  (artifacts,products) <- prepareArtifacts interfaces targets auxiliary retained hostBindings
  case preparedCompilationOutputIntent completion of
    NativeOriginals -> NativeOutputs artifacts <$> maybe (fail "native output lacks its product owner") pure products
    PortableExecutable -> pure (PortableOutputs artifacts)

prepareArtifactsWithProjection
  :: (forall a. Either ProjectionError a -> IO a)
  -> PreparedCompilationInterfaces
  -> [String] -> [String] -> Map.Map SymbolIdentity Word64 -> [HostBindingRepresentation]
  -> IO ([PreparedArtifact], Maybe PreparedCompilationProductContext)
prepareArtifactsWithProjection project (PreparedCompilationInterfaces completion directory interfaces) targets auxiliary retained hostBindings = do
  (artifacts,context) <- prepareArtifactsWithProjectionIntent PublishedTarget Nothing project interfaces directory completion targets auxiliary retained hostBindings
  pure (artifacts,PreparedCompilationProductContext (compilationIdentity completion) <$> context)

projectionBasis :: CompilerTiming -> PreparedPipelineResult -> Maybe WorldStageInputs
  -> Map.Map SymbolIdentity Word64 -> String -> [String] -> [HostBindingRepresentation]
  -> IO (PreparedModule,ProjectionContext)
projectionBasis projectionTiming prepared prior retainedGenerations firstTarget auxiliaryRoots hostBindings = do
  timing <- readTimingEnabled
  let targetModule = tcg_mod (prTargetTcGblEnv (pprPipelineResult prepared))
      matching = [preparedModule | preparedModule <- pprModules prepared,
        pmModule preparedModule == targetModule]
  preparedModule <- case matching of
    [value] -> pure value
    values -> ioError (userError ("prepared target module selection was not unique: " ++ show (length values)))
  baseContext <- measureCompilerTimingPhase projectionTiming Projection $ prepareCompilerProjectionContext prepared retainedGenerations (pmModule preparedModule)
    firstTarget auxiliaryRoots (case mapMaybe hostBindingRepresentationJsonAuthority hostBindings of
      authority : _ -> Just authority
      [] -> Nothing)
  firstContext <- timeDetailPhase timing "world_projection" "stage_bindings" $
    maybe (pure baseContext) (\inputs -> withWorldStageBindings inputs baseContext) prior
  pure (preparedModule,firstContext)

-- A private entry has no importable HOME row. Preview needs precisely the
-- instance closure selected at checking time, including package orphans.
data TargetOwnership
  = PublishedTarget
  | PrivateTarget !BS.ByteString ![Module] ![Module] !HomeInstanceInventory

segmentTargetOwnership :: PreparedCompilation -> IO TargetOwnership
segmentTargetOwnership completion = do
  inputs <- maybe (throwIO WorldCellCorrupt) pure (preparedCompilationWorldInputs completion)
  let result = pprPipelineResult (compilationResult completion)
  case (worldCellResidentSource inputs, prPrivateDriverInstanceOwners result) of
    (Nothing, Nothing) -> pure PublishedTarget
    (Just body, Just (orphans,families,inventory)) ->
      pure (PrivateTarget (artifactDigestBytes body) orphans families inventory)
    _ -> throwIO WorldCellCorrupt

encodeInstanceOwners :: [Module] -> Encoding
encodeInstanceOwners owners = encodeListLen (fromIntegral (length owners)) <> foldMap encodeInstanceOwner owners

encodeInstanceOwner :: Module -> Encoding
encodeInstanceOwner owner = encodeListLen 2 <> encodeString (T.pack (unitString (moduleUnit owner)))
      <> encodeString (T.pack (moduleNameString (moduleName owner)))

encodeHomeInstances :: HomeInstanceInventory -> Encoding
encodeHomeInstances rows = encodeListLen (fromIntegral (length rows)) <> foldMap encode rows
  where
    encode (owner,classes,families) = encodeListLen 3 <> encodeInstanceOwner owner
      <> names classes <> names families
    names values = encodeListLen (fromIntegral (length values)) <> foldMap (encodeString . T.pack) values

prepareArtifactsWithProjectionIntent
  :: TargetOwnership -> Maybe WorldStageInputs -> (forall a. Either ProjectionError a -> IO a)
  -> OriginalInterfaceArtifacts -> FilePath -> PreparedCompilation
  -> [String] -> [String] -> Map.Map SymbolIdentity Word64 -> [HostBindingRepresentation]
  -> IO ([PreparedArtifact], Maybe PreparedProductContext)
prepareArtifactsWithProjectionIntent _ inputs _ _ _ completion [] _ _ _ =
  withPreparationInputs completion inputs (\_ _ _ _ -> pure ([], Nothing))
prepareArtifactsWithProjectionIntent ownership prior project originalInterfaces outDir completion targets@(firstTarget : _) auxiliaryRoots retainedGenerations hostBindings =
  withCompilerTiming WorldProjection $ \projectionTiming -> withPreparationInputs completion prior $ \prepared recoveryCaches executor _ -> do
    timing <- readTimingEnabled
    logger <- readLogger "tidepool.compiler.projection"
    let intent = preparedCompilationOutputIntent completion
        result = pprPipelineResult prepared
        hscEnv = prHscEnv result
        modules = pprModules prepared
        candidates = pprAcceptedCandidates prepared
        exactScope = compilationScope <$> preparedExactCompilation prepared
        priorNative = prior >>= worldStagePriorOriginals
    (preparedModule,firstContext) <- projectionBasis projectionTiming prepared prior retainedGenerations
      firstTarget auxiliaryRoots hostBindings
    let targetModule = pmModule preparedModule
        entryFor target = (projectionEntry firstContext) {symbolOccurrence = T.pack target}
    (homeSelection,productContext,admittedOriginalBinders,
      originalGroupMetadata,originalPackageGlobals) <- case intent of
      PortableExecutable -> do
        unless (isNothing exactScope && null candidates && Map.null retainedGenerations
            && null hostBindings) $
          fail "portable output cannot consume retained native or host-binding inputs"
        pure (prepareHomeSelection (firstContext {projectionCurrentOriginals = Map.empty})
          (prepareHomeIndex modules),Nothing,Set.empty,Map.empty
          ,const (Right emptyOriginalExternalDemand))
      NativeOriginals -> do
        let executable = case ownership of
              PublishedTarget -> ExecutableOutputRoots
              PrivateTarget{} -> PrivateExecutableOutputRoots
            outputRoots = executable (projectionEntry firstContext)
              (map entryFor (tail targets)) (projectionAuxiliaryRoots firstContext)
        originals <- admitCompilationOriginals
          projectionTiming completion prior originalInterfaces outDir firstContext outputRoots
        let inventory = compilationInventory originals
            productContext = compilationProducts originals
            admittedOriginalBinders = compilationBinders originals
            stage = currentNativeInventory inventory
            roots = map entryFor targets
            index = currentOriginalHomeIndex inventory
        (selection, rootAdmission) <- case compilationRootScope originals of
          Right scope -> do
            selected <- prepareTargetHomeSelection timing scope firstContext index
            pure (selected, Right ())
          Left failure@TargetRootWithoutCurrentGroup{} -> case
              lookup targetModule (preparedModuleProductOutcomes (preparedProductInventory productContext)) of
            Just (Left UnavailableOriginalHomeDependencies{})
              | Just _ <- exactScope >>= scopeActivationPreview -> do
              -- Module settlement is atomic. Only the actual executable can
              -- distinguish a selected unavailable dependency from a sibling's.
              current <- Set.fromList <$> project (preparedTopIdentities [preparedModule])
              unless (all (\root -> Set.member root current && Set.notMember root (inventoryOriginalBinders stage)) roots)
                (throwIO failure)
              let diagnostic = firstContext {projectionCurrentOriginals = inventoryOriginalBindings stage}
              pure (prepareHomeSelection diagnostic index, Left failure)
            _ -> throwIO failure
          Left failure -> throwIO failure
        let originalPackageGlobals seeds = rootAdmission >>
              requiredAdmittedOriginalPackageDemand stage (Map.keysSet retainedGenerations) seeds
        pure (selection,Just productContext,admittedOriginalBinders,
          currentOriginalGroupMetadata inventory,originalPackageGlobals)
    let contextFor target = (homeSelectionContext homeSelection) {projectionEntry = entryFor target}
    finalProjections <- newIORef Map.empty
    finalDependencySelections <- newIORef Map.empty
    nativeUseObligations <- newIORef Map.empty
    nativePackageObligations <- newIORef Map.empty
    let originalReference identity = case Map.lookup identity (pprOriginalReferences prepared) of
          Just reference -> Just reference
          Nothing -> stagedOriginalReference priorNative identity
        mergePackageObligations = foldM (\known (identity,seal) -> do
          forM_ (Map.lookup identity known) $ \old -> unless (old == seal)
            (throwIO (NativePackageSealConflict identity))
          pure (Map.insert identity seal known))
        demandPackages entry packageRoots recovered projectTarget = do
          let target = T.unpack (symbolOccurrence entry)
              roots = Set.toAscList (Set.fromList (map preparedRootIdentity packageRoots))
              context = contextFor target
              reachabilityContext = context
                { projectionAuxiliaryRoots = projectionAuxiliaryRoots context ++ roots }
          requirePreparedRecoveryPublication target recovered
          pending <- timePhase timing "prepared_project" $ case intent of
            PortableExecutable -> do
              selected <- project (prepareComponentProjectionWithReachability reachabilityContext
                (closureHomeModules recovered) (closureComponentSelections recovered) (closureReachability recovered))
              PortableCandidate <$> project (projectSelectedCandidateWithHostBindings hostBindings selected)
            NativeOriginals -> projectTarget hostBindings >>= fmap NativeProjection . project
          let globals = case pending of
                PortableCandidate candidate -> candidateGlobals candidate
                NativeProjection projection -> packageProjectionGlobals projection
          let executableGlobals = requireOriginalExecutableGlobals hscEnv admittedOriginalBinders globals
          case executableGlobals of
            Right () -> pure ()
            Left failure -> do
              acquired <- readIORef nativeUseObligations
              logTrace logger "projection.original_import_refused"
                [ ("target", LogText target)
                , ("failure", LogText (show failure))
                , ("retained_count", LogInteger (fromIntegral (Map.size retainedGenerations)))
                , ("retained_sample", LogText (show (take 32 (Map.toAscList retainedGenerations))))
                , ("original_reference_count", LogInteger (fromIntegral (Map.size (pprOriginalReferences prepared))))
                , ("original_reference_sample", LogText (show (take 32 (Map.keys (pprOriginalReferences prepared)))))
                , ("native_replies_acquired", LogInteger (fromIntegral (Map.size acquired)))
                ]
          project executableGlobals
          demand <- either throwIO pure
            (originalPackageGlobals (case pending of
              PortableCandidate candidate -> map (ExternalOriginalReference . globalIdentity)
                (filter (isNothing . globalRequiredGeneration) (candidateGlobals candidate))
              NativeProjection projection -> packageProjectionDemandSeeds projection))
          let required = originalExternalPackageGlobals demand
          let uses = Set.fromList [(identity,reference) | identity <- required
                , reference <- maybe [] pure (originalReference identity)]
              packages = Set.fromList [identity | identity <- required,isNothing (originalReference identity)]
          answered <- readIORef nativeUseObligations
          let pendingUses = Set.toAscList (uses `Set.difference` Map.keysSet answered)
          unless (null pendingUses) $ do
            inputs <- maybe (throwIO WorldCellUnsupported) pure prior
            countCompilerWork projectionTiming NativeCallbacks 1
            received <- measureCompilerTimingPhase projectionTiming NativeCallbackWait
              (exchangeWorldNativeDemand inputs (nativeDependencyQuery pendingUses))
            known <- readIORef nativePackageObligations
            combined <- foldM mergePackageObligations known (map (Map.toAscList . nativeDependencyPackages) (Map.elems received))
            writeIORef nativePackageObligations combined
            -- Acquisition is stage-wide; each final projection below selects
            -- only the entries reached from this target's actual native roots.
            modifyIORef' nativeUseObligations (Map.union received)
          acquired <- readIORef nativeUseObligations
          obligations <- foldM (\selected use -> do
            rows <- maybe (throwIO (NativeReplyCorrupt "missing acquired native use")) pure (Map.lookup use acquired)
            mergePackageObligations selected (Map.toAscList (nativeDependencyPackages rows))) Map.empty (Set.toAscList uses)
          originalImports <- Map.fromList <$> forM (Set.toAscList uses) (\use@(identity,reference) -> do
            rows <- maybe (throwIO (NativeReplyCorrupt "missing acquired native use")) pure (Map.lookup use acquired)
            pure ((reference,identity),Map.keys (nativeDependencyPackages rows)))
          let additions = Set.toAscList ((packages `Set.union` Map.keysSet obligations)
                `Set.difference` Set.fromList roots)
          if null additions then do
            final <- case pending of
              PortableCandidate _ -> do
                -- Discovery roots select bodies, but only consumer roots issue
                -- the final executable's auxiliary answer evidence.
                selectedFinal <- project (prepareComponentProjectionWithReachability context
                  (closureHomeModules recovered) (closureComponentSelections recovered) (closureReachability recovered))
                candidateFinal <- project (projectSelectedCandidateWithHostBindings hostBindings selectedFinal)
                (program,constructors) <- project (finalizePreparedCandidate candidateFinal)
                pure (PortableFinal program constructors roots)
              NativeProjection projection -> do
                paired <- attachPreparedPackageDemand projection demand originalImports >>= project
                let defining = packageTargetInterfaces paired
                    moduleOf identity = mkModule (stringToUnit (T.unpack (symbolUnit identity)))
                      (mkModuleName (T.unpack (symbolModule identity)))
                    packageImports = packageTargetImportedOwners paired
                    imported = Set.union packageImports $ Set.fromList
                      [moduleOf (Execution.globalIdentity global)
                      | global <- programGlobals (packageTargetProgram paired)
                      , not (isHomeUnit (hsc_home_unit hscEnv) (moduleUnit (moduleOf (Execution.globalIdentity global))))]
                unless (all (not . isHomeUnit (hsc_home_unit hscEnv) . moduleUnit) packageImports)
                  (fail "package product imports a HOME compiler owner")
                expected <- foldM (\known (identity,seal) -> do
                  let owner = moduleOf identity
                  forM_ (Map.lookup owner known) $ \old -> unless (old == seal)
                    (throwIO (NativePackageSealConflict identity))
                  pure (Map.insert owner seal known)) defining (Map.toAscList obligations)
                captures <- capturePreparedPackageInterfaces (packagePreparationEnvironment (compilerPackagePreparation recoveryCaches)) (compilerOwnerIface recoveryCaches)
                  [(owner,Map.lookup owner expected)
                  | owner <- Set.toAscList (Set.unions [imported,Map.keysSet defining,Map.keysSet expected])]
                  >>= either (fail . show) pure
                let recorded = Map.fromListWith Set.union
                      [((packageUnit witness,packageModule witness),Set.singleton (packageSha256 witness))
                      | evidence <- Map.elems (pprPackageImports prepared),witness <- packageInterfaces evidence]
                forM_ (Map.toAscList captures) $ \(owner,body) ->
                  forM_ (Map.lookup (unitString (moduleUnit owner),moduleNameString (moduleName owner)) recorded) $ \seals ->
                    unless (seals == Set.singleton (artifactSha256 body))
                      (fail "captured package interface differs from the actual source dependency")
                pure (NativeFinal paired captures roots)
            terminals <- nativeDependencyTerminals acquired uses
            modifyIORef' finalDependencySelections (Map.insert entry terminals)
            modifyIORef' finalProjections (Map.insert entry final)
            pure []
          else do
            identifiers <- resolvePackageGlobals (compilerOwnerIface recoveryCaches)
              (pprPackageSource prepared) hscEnv additions >>= either (ioError . userError) pure
            unless (map preparedRootIdentity identifiers == additions) $
              ioError (userError "package recovery root differs from canonical original global")
            pure identifiers
    let checkDependency identity = forM_ (preparedCompilationWorldInputs completion >>= worldCellDependencyBasis) $ \basis ->
          requireUnambiguousDependencySymbols basis (Set.singleton identity)
    recover <- newPreparedRecoveryWithDemandAndReuse (compilerPackagePreparation recoveryCaches)
      (compilerPackageExpansion recoveryCaches) checkDependency (Just (pprReuseContext prepared)) (Just executor) demandPackages
      hscEnv (compilerFatIface recoveryCaches) (compilerOwnerIface recoveryCaches)
      (compilerPreparedBodies recoveryCaches) homeSelection []
    artifacts <- forM targets $ \target -> do
      let context = contextFor target
      -- The same component ledger closes ordinary dependencies and exact
      -- original-package demand before the final candidate is flattened.
      closed <- measureCompilerTimingPhase projectionTiming Projection $ timePhase timing "prepared_recover" (recover (projectionEntry context))
      let recovered = preparedRecoveryClosure closed
      final <- readIORef finalProjections >>= maybe
        (fail "closed recovery did not issue its final projection") pure . Map.lookup (projectionEntry context)
      let (program,constructors,roots,packageTarget) = case final of
            PortableFinal output declarations required -> (output,declarations,required,Nothing)
            NativeFinal output _ required ->
              (packageTargetProgram output,packageTargetConstructors output,required,Just output)
      reportRecoveryResiduals target (closureFailures recovered)
      when (intent == PortableExecutable) $ do
        let homeUnit = T.pack (unitString (moduleUnit targetModule))
            unresolvedHome = [Execution.globalIdentity global | global <- programGlobals program
              , symbolUnit (Execution.globalIdentity global) == homeUnit]
        unless (null unresolvedHome) $
          fail ("portable output has unresolved home imports: " ++ show unresolvedHome)
      let packageDefinitions = maybe Map.empty packageTargetDefinitions packageTarget
          localDefinitions = Set.fromList
            [identity | group <- programBindings program
            , Execution.TopBinding identity _ <- case group of
                Execution.NonRecursive binding -> [binding]
                Execution.Recursive bindings -> bindings]
          missing = [root | root <- roots, Set.notMember root localDefinitions, Map.notMember root packageDefinitions]
      unless (null missing) $
        ioError (userError ("required original-group package root has no executable definition: " ++ show missing))
      bytes <- measureCompilerTimingPhase projectionTiming OutputEncoding $ timePhase timing "prepared_encode" $
        evaluate (maybe (encodeWireProgram program) packageTargetProgramBytes packageTarget)
      let admitted = Set.fromList (map siteId (programSites program))
          yieldSites =
            [ site
            | preparedModule' <- closureModules recovered
            , site <- pmYieldSites preparedModule'
            , Tidepool.EffectSchema.ysSite site `Set.member` admitted
            ]
      selectedMetadata <- case packageTarget of
        Nothing -> pure []
        Just output -> do
          current <- forM (Set.toAscList (packageTargetCurrentHomeGroups output)) $ \(unit,name,ordinal) ->
            let coordinate = (T.pack unit,T.pack name,Nothing,ordinal)
            in maybe (fail ("current original group lacks producer-sealed metadata: " ++ show coordinate)) pure
              (Map.lookup coordinate originalGroupMetadata)
          previous <- forM (Map.keys (packageTargetPriorHomeImports output)) $ \coordinate -> do
            inputs <- maybe (fail "prior original group demand lacks World stage inputs") pure prior
            either fail pure (lookupStageGroupMetadata inputs coordinate)
          pure (current ++ previous)
      -- Local/package sites are sealed in this phase. Imported original sites
      -- retain the exact interface witnesses sealed by their producing stage.
      targetSites <- forM (yieldSites ++ maybe [] packageTargetYieldSites packageTarget) $ \site -> do
        witnesses <- forM (Tidepool.EffectSchema.ysInputTypeWitnesses site) $ \witness ->
          maybe (pure Nothing) (sealCheckedTypeWitness originalInterfaces) witness
        pure site { Tidepool.EffectSchema.ysInputTypeWitnesses = witnesses }
      sealedSites <- either (fail . ("conflicting executable site metadata: " ++) . show) pure
        (Tidepool.EffectSchema.mergeYieldSites (targetSites ++ concatMap snd selectedMetadata))
      terminals <- readIORef finalDependencySelections >>= maybe
        (fail "closed recovery lacks its dependency selection") pure . Map.lookup (projectionEntry context)
      pure (PreparedArtifact target program bytes (constructors ++ concatMap fst selectedMetadata) sealedSites
        packageTarget terminals)
    finalResults <- forM targets $ \target -> do
      let entry = entryFor target
      final <- readIORef finalProjections >>= maybe
        (fail "closed recovery did not issue its final projection") pure . Map.lookup entry
      pure (target, final)
    let packageTargets = [(name, paired, additions)
          | (name, NativeFinal paired additions _) <- finalResults]
    captures <- foldM (\known (_,_,additions) -> foldM (\selected (owner,body) -> do
      forM_ (Map.lookup owner selected) $ \old -> unless (artifactSha256 old == artifactSha256 body)
        (fail "targets disagree on their actual package interface capture")
      pure (Map.insert owner body selected)) known (Map.toAscList additions)) Map.empty packageTargets
    completedContext <- timeDetailPhase timing "world_projection" "package_targets" $ case intent of
      PortableExecutable -> pure Nothing
      NativeOriginals -> do
        provenance <- preparedCompilationNativeProvenance completion
        products <- maybe (fail "native projection lacks its actual product context") pure productContext
        Just <$> retainPreparedPackageTargets provenance
          [paired | (_, paired, _) <- packageTargets] captures products
    pure (artifacts, completedContext)

-- The pure preview boundary preserves only this chosen executable-demand
-- failure. Every other projection, source, authority, or IO failure keeps its
-- ordinary rejection path.
newtype PreviewOriginalDependenciesUnavailable = PreviewOriginalDependenciesUnavailable [SymbolIdentity]
  deriving Show
instance Exception PreviewOriginalDependenciesUnavailable

requirePreviewProjection :: Either ProjectionError a -> IO a
requirePreviewProjection = \case
  Left (UnavailableOriginalHomeDependencies identities) ->
    throwIO (PreviewOriginalDependenciesUnavailable identities)
  result -> requireProjection result

requireProjection :: Either ProjectionError a -> IO a
requireProjection = \case
  Left (RejectedTypedSite message) -> throwIO (SourceRejection (T.unpack message))
  Left failure -> ioError (userError ("prepared projection failed: " <> show failure))
  Right projected -> evaluate projected

reportRecoveryResiduals :: String -> [RecoveryFailure] -> IO ()
reportRecoveryResiduals _ [] = pure ()
reportRecoveryResiduals target failures =
  compilerDiagnostic $ "  Prepared recovery residuals (" ++ target ++ "): "
    ++ show failures

renderAsksJson :: [Tidepool.EffectSchema.YieldSite] -> String
renderAsksJson sites = "[" ++ intercalate "," (map renderAskJson sites) ++ "]"

-- | Filter the standard prepared-turn auxiliary root names
-- ('preparedResumeTargetName' and the generic apply roots) down to those the
-- module actually defines as top-level binders. Shared by 'processFile' and
-- 'runTurnMode' so both admit the executable scaffold's auxiliary roots
-- exactly when a compiled module (e.g. the harness's fused turn module)
-- defines them, and admit nothing extra for an ordinary module with no
-- scaffold.
standardAuxiliaryRoots :: BindingFacts -> [String]
standardAuxiliaryRoots facts =
  [ name
  | name <- [ preparedResumeTargetName, preparedApplyEntryTargetName
            , preparedApplyValueTargetName
            ]
  , bindingHasName facts name
  ]

writePreparedArtifacts :: FilePath -> [PreparedArtifact] -> IO [FilePath]
writePreparedArtifacts outDir artifacts = forM artifacts $ \artifact -> do
  let name = paTarget artifact ++ ".prepared.cbor"
      output = outDir </> name
  BS.writeFile output (paBytes artifact)
  compilerDiagnostic $ "  Wrote: " ++ output ++ " (prepared execution)"
  pure name

data YieldSiteDelivery = SeparateYieldSites | InlineYieldSites

writePreparedSidecars
  :: YieldSiteDelivery -> FilePath -> BindingFacts -> Maybe T.Text -> [T.Text]
  -> [PreparedArtifact] -> IO [FilePath]
writePreparedSidecars delivery outDir facts capturedType warnings artifacts = do
  let constructors = concatMap paConstructors artifacts
  metadata <- either (ioError . userError . show) pure (metadataForConstructors constructors)
  let hasIO = any (bindingHasIO facts . paTarget) artifacts
      metaBytes = encodeMetadata metadata hasIO capturedType warnings
  BS.writeFile (outDir </> "meta.cbor") metaBytes
  auxiliary <- case delivery of
    InlineYieldSites -> pure [] -- TurnOut carries the same typed sites.
    SeparateYieldSites -> do
      let multiple = length artifacts > 1
      forM artifacts $ \artifact -> do
        let asksName = if multiple then paTarget artifact ++ ".asks.json" else "asks.json"
        writeFile (outDir </> asksName) (renderAsksJson (paYieldSites artifact))
        pure asksName
  pure ("meta.cbor":auxiliary)

-- This initial slice performs actual whole-segment inference/output emission
-- from captured current canonical source imports and exact checked-value
-- aliases whose types need only fixed packages. Other closures are refused.
-- It never
-- constructs an ExactScope or publishes a runtime world during compilation.
-- Per-item facts admitted for one held-world cell. Authored identity, captures,
-- signatures, issued interface and artifact are correlated by exact identity
-- before any terminal manifest or response is exposed.
data WorldCellItemSource = WorldCellItemSource
  { worldCellItemTyped :: TypedItem
  , worldCellItemSourceIdentity :: HeldWorldCellItem
  , worldCellItemBindings :: ResolvedTypedItemBindings
  , worldCellItemSignatures :: [CheckedSignature]
  , worldCellItemArtifact :: Maybe (SymbolIdentity,PreparedArtifact)
  }

worldCellItemCaptures :: WorldCellItemSource -> [BoundBinder]
worldCellItemCaptures = resolvedTypedItemBinders . worldCellItemBindings

worldCellItemInterface :: WorldCellItemSource -> Maybe CapturedSessionInterface
worldCellItemInterface = resolvedTypedItemInterface . worldCellItemBindings

data PreparedWorldCellItem = PreparedWorldCellItem
  { preparedWorldCellItemManifest :: (Word64,PlannedCellSlot,BS.ByteString)
  , preparedWorldCellObservation :: Maybe CellExpressionPlan
  }

-- These outputs remain private until every admitted stage has completed. The
-- admission owns the compiler cursor; this record owns only emitted DATA.
data PreparedWorldCellStage products = PreparedWorldCellStage
  { preparedWorldStageItems :: [PreparedWorldCellItem]
  , preparedWorldStageSource :: String
  , preparedWorldStageCompilerInputs :: [WorldCellInputReference]
  , preparedWorldStageExecutionInputs :: Set.Set (SymbolIdentity,Word64)
  , preparedWorldStageRuntimeReferences :: [WorldCellInputReference]
  , preparedWorldStageDependencyReferences :: [DependencyTerminal]
  , preparedWorldStageFiles :: [(FilePath,(BS.ByteString,Maybe Word64))]
  , preparedWorldStageTypedPlans :: [TypedSegmentPlan]
  , preparedWorldStageReceiptFields :: Encoding
  , preparedWorldStageCompletion :: PreparedCompilation
  , preparedWorldStageProducts :: products
  }

correlateWorldCellItems
  :: [TypedItem] -> [PreparedArtifact] -> [HeldWorldCellItem]
  -> [ResolvedTypedItemBindings] -> [(Int,[CheckedSignature])] -> IO [WorldCellItemSource]
correlateWorldCellItems typedItems artifacts sourceItems captures signatures = do
  let itemPlan item = typedItemPlan item
      itemOrdinal = plannedItemOrdinal . itemPlan
      itemTarget = plannedItemEntry . itemPlan
      expected = Set.fromList (map itemOrdinal typedItems)
      targets = Set.fromList [itemTarget item | item <- typedItems, Just _ <- [typedItemRoot item]]
  unless (Set.size expected == length typedItems)
    (fail "world typed items repeat an item ordinal")
  unless (Set.size (Set.fromList (map itemTarget typedItems)) == length typedItems)
    (fail "world typed items repeat an item target")
  capturesByItem <- uniqueEntries "world item captures" resolvedTypedItemOrdinal captures
  signaturesByItem <- Map.map snd <$> uniqueEntries "world item capture signatures" fst signatures
  unless (Map.keysSet capturesByItem == expected)
    (fail "world item captures do not cover exactly the typed items")
  unless (Map.keysSet signaturesByItem == expected)
    (fail "world item capture signatures do not cover exactly the typed items")
  artifactsByTarget <- uniqueEntries "world item artifacts" paTarget artifacts
  unless (Map.keysSet artifactsByTarget == targets)
    (fail "world item artifacts do not cover exactly the typed items")
  sourceByKey <- uniqueEntries "world admitted execution items" heldWorldCellItemOrdinal sourceItems
  unless (Map.keysSet sourceByKey == expected)
    (fail "world admitted items do not cover exactly the typed items")
  sources <- forM typedItems $ \item -> do
    let plan = itemPlan item
        key = plannedItemOrdinal plan
    source <- maybe (fail "world typed item lost its admitted source identity") pure
      (Map.lookup key sourceByKey)
    selected <- maybe (fail "world typed item lost its captures") pure
      (Map.lookup key capturesByItem)
    itemSignatures <- maybe (fail "world typed item lost its capture witnesses") pure
      (Map.lookup key signaturesByItem)
    artifact <- case typedItemRoot item of
      Just root -> do
        output <- maybe (fail "world typed item lost its prepared artifact") pure
          (Map.lookup (plannedItemEntry plan) artifactsByTarget)
        pure (Just (preparedRootIdentity root,output))
      Nothing -> do
        unless (heldWorldCellItemSlot source == PlannedExpression
          && (typedObservationLift <$> typedItemObservation item) == Just PureObservation
          && null (resolvedTypedItemBinders selected) && null itemSignatures
          && isNothing (resolvedTypedItemInterface selected)) (throwIO WorldCellCorrupt)
        pure Nothing
    pure (WorldCellItemSource item source selected itemSignatures artifact)
  pure sources
  where
    uniqueEntries label key values = do
      let keyed = Map.fromList [(key value,value) | value <- values]
      unless (length values == Map.size keyed)
        (fail (label ++ " repeat an item identity"))
      pure keyed

prepareWorldCell :: BoundCompilerRequest -> IO (Either WorldCellRefusal [PreparedCompilation])
prepareWorldCell bound = case boundAdmittedOperation bound of
  AdmittedWorldCellPrepare question -> prepareWorldCellQuestion bound question
  _ -> throwIO CheckedPurposeMismatch

prepareWorldCellQuestion :: BoundCompilerRequest -> WorldCellPrepareRequest -> IO (Either WorldCellRefusal [PreparedCompilation])
prepareWorldCellQuestion bound question = withCompilerTiming WorldPreparation $ \_ -> do
  admitted <- boundWorldCellPreparation bound
  case admitted of
    Left refusal -> rejected refusal
    Right preparation
      | let initial = heldWorldCellPlan preparation
      , null (cellPlanItems initial) -> writeResult (Right []) (encodeCellOut initial [] [] "") [] [] [] >> pure (Right [])
      | otherwise -> do
          let initial = heldWorldCellPlan preparation
          attempted <- trySynchronous (prepareStages preparation Nothing Set.empty [])
          case attempted of
            Right stages -> do
              let items = concatMap preparedWorldStageItems stages
                  observations = encodeCellOut initial [] (mapMaybe preparedWorldCellObservation items)
                    (concatMap preparedWorldStageSource stages)
                  common = concatMap preparedWorldStageFiles stages
                  plans = concatMap preparedWorldStageTypedPlans stages
              unless (map (\item -> let (ordinal,_,_) = preparedWorldCellItemManifest item in ordinal) items
                    == map fst (heldWorldCellSlots preparation)
                  && Map.size (Map.fromList common) == length common)
                (throwIO WorldCellCorrupt)
              writeResult (Right items) observations common plans (map encodeStageReceipt stages)
              pure (Right (map preparedWorldStageCompletion stages))
            Left failure -> case fromException failure of
              Just refusal -> rejected refusal
              Nothing -> case fromException failure of
                Just policy@(WorldModulePolicyFailure _ _) -> do
                  emitWorldAcquisitionRejection "world cell policy" (worldCellPrepareOutput question) (show policy)
                  rejected WorldCellUnsupported
                Nothing -> throwIO failure
  where
    rejected refusal = writeResult (Left refusal) BS.empty [] [] [] >> pure (Left refusal)
    prepareStages preparation prior earlierSelected reversed = do
      next <- nextStage preparation
      case next of
        Nothing -> pure (reverse reversed)
        Just stage -> do
          let initial = heldWorldCellStagePlan stage
              offset = heldWorldCellStageOffset stage
              stageDirectory = directory </> "stage-" ++ show offset
          output <- case cellPlanItems initial of
            [item] | sbKind (cellAnalysisVerdict item) == KDecl ->
              prepareDeclaration preparation prior earlierSelected stageDirectory stage
            _ -> prepareSegment preparation prior earlierSelected stageDirectory initial
          let needed = preparedWorldStageExecutionInputs output
              current = preparedWorldStageCompilerInputs output
              currentKeys = Set.fromList (map worldCellInputReferenceBinding current)
              inherited = Set.toAscList earlierSelected
          -- A stage owns its actual demand. Earlier compiler availability is
          -- insufficient: only an already selected capture can be inherited.
          _ <- either throwIO pure (selectWorldCellExecutionInputReferences needed (current ++ inherited))
          direct <- either throwIO pure (selectWorldCellExecutionInputReferences needed current)
          transitive <- either throwIO pure (selectWorldCellExecutionInputReferences
            (needed `Set.difference` currentKeys) inherited)
          let selected = Set.fromList (direct ++ transitive)
          inputs <- maybe (throwIO WorldCellCorrupt) pure
            (preparedCompilationWorldInputs (preparedWorldStageCompletion output))
          sourceDependencies <- maybe (pure []) (selectDependencyTerminals needed) (worldCellDependencyBasis inputs)
          let dependencies = Set.toAscList (Set.fromList (sourceDependencies ++ preparedWorldStageDependencyReferences output))
          unless (needed `Set.isSubsetOf` Set.fromList
              (map worldCellInputReferenceBinding (Set.toAscList selected) ++ map terminalBinding dependencies))
            (throwIO WorldCellCorrupt)
          completedProducts <- completeWorldProducts (preparedWorldStageProducts output)
            needed (Set.toAscList selected) (preparedWorldStageDependencyReferences output)
          let finalizedOutput = output {preparedWorldStageRuntimeReferences=Set.toAscList selected
                ,preparedWorldStageDependencyReferences=dependencies
                ,preparedWorldStageProducts=completedProducts}
          prepareStages preparation (Just completedProducts)
            (Set.union earlierSelected selected) (finalizedOutput:reversed)
    -- Parsed demand sees the current source, but a retained Original's
    -- unfolding may reference an input selected by an earlier stage. Loan only
    -- those issued references to projection; the actual reached globals below
    -- still select the stage's runtime inputs and preserve their original facts.
    projectionInputGenerations completion earlierSelected = do
      inputs <- maybe (throwIO WorldCellCorrupt) pure (preparedCompilationWorldInputs completion)
      let references = worldCellCompilerInputReferences inputs ++ Set.toAscList earlierSelected
          bindings = Set.fromList (map worldCellInputReferenceBinding references)
      _ <- either throwIO pure (selectWorldCellExecutionInputReferences bindings references)
      sourceGenerations <- maybe (pure Map.empty) frozenDependencyGenerations (worldCellDependencyBasis inputs)
      logger <- readLogger "tidepool.compiler.projection"
      logTrace logger "projection.input_generations"
        [ ("direct_count", LogInteger (fromIntegral (Map.size (worldCellRetainedGenerations inputs))))
        , ("source_dependency_count", LogInteger (fromIntegral (Map.size sourceGenerations)))
        , ("source_dependency_sample", LogText (show (take 32 (Map.toAscList sourceGenerations))))
        , ("inherited_reference_count", LogInteger (fromIntegral (Set.size earlierSelected)))
        ]
      initialGenerations <- foldM (\known (symbol,generation) -> case Map.lookup symbol known of
        Nothing -> pure (Map.insert symbol generation known)
        Just old | old == generation -> pure known
        Just _ -> throwIO WorldCellCorrupt) (worldCellRetainedGenerations inputs) (Map.toAscList sourceGenerations)
      foldM (\generations (symbol,generation) -> case Map.lookup symbol generations of
        Nothing -> pure (Map.insert symbol generation generations)
        Just existing | existing == generation -> pure generations
        Just _ -> throwIO WorldCellCorrupt) initialGenerations (Set.toAscList bindings)
    nextStage preparation = case bound of
      BoundCompilerRequest scope _ _ _ _ _ _ -> scopedPrepareWorldCellStage scope preparation
    requireStage preparation = nextStage preparation >>= maybe (throwIO WorldCellCorrupt) pure
    directory = worldCellPrepareDirectory question
    offeredFiles = Set.fromList (worldCellPrepareFileOffer question)
    text = encodeString . T.pack
    base = rawWorldID (worldCellPrepareIdentity question)
    planDigest = SHA256.hash (worldCellPreparePlan question)
    admission = worldCellPrepareAdmission question
    refusalTag WorldCellUnsupported = 0
    refusalTag WorldCellUnavailable = 1
    refusalTag WorldCellCorrupt = 2
    encodeStageReceipt stage = encodeListLen 6 <> preparedWorldStageReceiptFields stage
      <> encodeListLen (fromIntegral (length (preparedWorldStageCompilerInputs stage)))
      <> foldMap encodeWorldCellInputReference (preparedWorldStageCompilerInputs stage)
      <> encodeListLen (fromIntegral (length (preparedWorldStageRuntimeReferences stage)))
      <> foldMap encodeWorldCellInputReference (preparedWorldStageRuntimeReferences stage)
      <> encodeListLen (fromIntegral (length (preparedWorldStageDependencyReferences stage)))
      <> foldMap encodeDependencyTerminal (preparedWorldStageDependencyReferences stage)
    encodeSlotGeneration slot = case slot of
      PlannedPrologue generation -> encodeWord64 generation
      PlannedDeclaration generation -> encodeWord64 generation
      PlannedBind generation -> encodeWord64 generation
      PlannedExpression -> encodeNull
    writeResult outcome observations common plans stages = withCompilerTiming WorldReceipt $ \receiptTiming ->
      writeMeasuredBytes receiptTiming (worldCellPrepareOutput question) $ toStrictByteString (encodeListLen 9 <> text "TPCWPREP12" <> encodeBytes base
        <> encodeBytes planDigest <> encodeBytes admission
        <> (case outcome of
          Left refusal -> encodeListLen 2 <> text "rejected" <> encodeWord64 (refusalTag refusal)
          Right items -> encodeListLen 2 <> text "prepared" <> encodeListLen (fromIntegral (length items))
            <> foldMap (\(ordinal,slot,sha) -> encodeListLen 3 <> encodeWord64 ordinal
              <> encodeSlotGeneration slot <> encodeBytes sha)
              (map preparedWorldCellItemManifest items))
        <> encodeBytes observations
        <> encodeListLen (fromIntegral (length common))
        <> foldMap (\(path,(sha,held)) -> encodeListLen (maybe 2 (const 3) held)
             <> text path <> encodeBytes sha <> foldMap encodeWord64 held) common
        <> encodeListLen (fromIntegral (length plans)) <> foldMap encodeTypedSegmentPlan plans
        <> encodeListLen (fromIntegral (length stages)) <> mconcat stages)
    prepareSegment preparation prior earlierSelected stageDirectory initial = withCompilerTiming WorldStage $ \stageTiming -> do
      createDirectoryIfMissing True stageDirectory
      preparedBatch <- newIORef Nothing
      attempt <- newIORef (0 :: Int)
      let compile _ = do
            issued <- requireStage preparation
            authored <- maybe (throwIO WorldCellCorrupt) pure (heldWorldCellStageTypedSource issued)
            index <- readIORef attempt
            modifyIORef' attempt (+1)
            writeIORef preparedBatch Nothing
            let stagingRoot = stageDirectory </> "typed-session-" ++ show index
                typedPlan = preparedTypedSegmentPlan authored
                prepare packageSource sources environment admissions typed = do
                  batch <- prepareTypedSegmentSessionBindings packageSource sources environment admissions typed stagingRoot
                  writeIORef preparedBatch (Just batch)
                  pure (typedSegmentSessionEnvironment batch,typedSegmentSessionGlobals batch,typedSegmentSessionInterfaces batch)
            completed <- compilePreparedWorldSegmentRequest bound
              (WithTypedSegmentPreparation prepare (PreparedSegmentProducts typedPlan Nothing))
            pure (issued,authored,completed)
      (_,(issued,authored,(completion,typed))) <- checkCellInstances compile initial
      batch <- readIORef preparedBatch >>= maybe (fail "world cell has no actual typed batch") pure
      withPreparedCompilation completion $ \prepared _ _ _ -> do
        let result = pprPipelineResult prepared
            typedPlan = preparedTypedSegmentPlan authored
            rendered = preparedTypedSegmentSource authored
            items = typedSegmentItems typed
            targets = [plannedItemEntry (typedItemPlan item) | item <- items, Just _ <- [typedItemRoot item]]
            bindingFacts = prBindingFacts result
            targetOwner = tcg_mod (prTargetTcGblEnv result)
        ownership <- segmentTargetOwnership completion
        actualTarget <- case [value | value <- pprModules prepared,pmModule value == targetOwner] of
          [value] -> pure value
          _ -> fail "world cell completion has no unique actual target"
        captures <- measureCompilerTimingPhase stageTiming CaptureSignatures $ either throwIO pure (resolveTypedSegmentBindings (pmIdentityResolver actualTarget) batch)
        signaturesByItem <- measureCompilerTimingPhase stageTiming CaptureSignatures $ forM items $ \item -> do
          signatures <- forM (typedItemCaptures item) $ \capture ->
            captureCheckedSignature (prHscEnv result)
              (plannedItemEntry (typedItemPlan item) ++ ":"
                ++ occNameString (nameOccName (idName (typedCaptureIdentifier capture)))) (typedCaptureType capture)
          pure (plannedItemOrdinal (typedItemPlan item),signatures)
        inputs <- bindPreparedWorldInputs completion prior
        originalInterfaces <- newPreparedWorldInterfaceArtifacts inputs stageDirectory
        retainedGenerations <- projectionInputGenerations completion earlierSelected
        let producedGenerations = Map.fromList [(preparedRootIdentity global,generation)
              | (global,generation) <- typedSegmentSessionRetainedGlobals batch]
        unless (Map.null (Map.intersection producedGenerations retainedGenerations))
          (throwIO WorldCellCorrupt)
        let generations = Map.union producedGenerations retainedGenerations
        (artifacts,context) <- measureCompilerTimingPhase stageTiming Projection $ case targets of
          [] -> withCompilerTiming WorldProjection $ \projectionTiming -> do
            -- A stage still certifies its checked source and selected compiler
            -- inputs even when it has no executable target or runtime roots.
            (_,basis) <- projectionBasis projectionTiming prepared (Just inputs) generations scaffoldTargetName [] []
            originals <- admitCompilationOriginals projectionTiming completion (Just inputs)
              originalInterfaces stageDirectory basis (case ownership of
                PublishedTarget -> CheckedOnlyOutputRoots
                PrivateTarget{} -> PrivateCheckedOnlyOutputRoots)
            pure ([],Just (compilationProducts originals))
          _ -> prepareArtifactsWithProjectionIntent ownership (Just inputs) requireProjection
            originalInterfaces stageDirectory completion targets (standardAuxiliaryRoots bindingFacts)
            generations (typedSegmentSessionBindingRepresentations batch)
        correlated <- correlateWorldCellItems items artifacts (heldWorldCellStageItems issued) captures
          signaturesByItem
        products <- maybe (fail "world cell has no actual original inventory") pure context
        pendingProducts <- measureCompilerTimingPhase stageTiming StageOriginalProducts $
          stageWorldProducts (worldCellPrepareRowOffer question) offeredFiles originalInterfaces stageDirectory inputs products
        let staged = pendingWorldNative pendingProducts
        preparedItemsWithInputs <- forM correlated $ \correlatedItem -> do
          let item = worldCellItemTyped correlatedItem
              sourceItem = worldCellItemSourceIdentity correlatedItem
              selected = worldCellItemCaptures correlatedItem
              itemSignatures = worldCellItemSignatures correlatedItem
              itemPlan = typedItemPlan item
              ordinal = plannedItemOrdinal itemPlan
              generation = plannedItemGeneration itemPlan
              child = directory </> "item-" ++ show ordinal
              header width tag = encodeListLen width <> text tag
                <> encodeBytes base <> encodeBytes planDigest <> encodeBytes admission
                <> encodeWord64 (fromIntegral ordinal) <> maybe encodeNull encodeWord64 generation
                <> text (typedSegmentPlanDigest typedPlan) <> encodeBytes (heldWorldCellItemSourceDigest sourceItem)
                <> text (plannedItemEntry itemPlan)
          createDirectoryIfMissing True child
          (description,executionInputs) <- case worldCellItemArtifact correlatedItem of
            Nothing -> do
              let warnings = prWarnings result
              let tag = case ownership of
                    PrivateTarget{} -> "TPCWDISCARD2"
                    PublishedTarget -> "TPCWDISCARD1"
              pure (toStrictByteString (header 10 tag
                <> encodeListLen (fromIntegral (length warnings)) <> foldMap text warnings),Set.empty)
            Just (root,artifact) -> do
              let output = artifact {paTarget=preparedScaffoldTargetName}
                  names = map (T.pack . bbName) selected
                  turn = case ownership of
                    PrivateTarget{} -> encodePrivateBind names selected (paYieldSites output)
                    PublishedTarget -> encodeTurnOut (TBind names 0 selected (paYieldSites output) (T.pack rendered))
              packageTarget <- maybe (fail "World item lost its paired package projection") pure
                (paPackageTarget output)
              sidecarFiles <- measureCompilerTimingPhase stageTiming OutputMaterialization $ writePreparedSidecars InlineYieldSites child bindingFacts Nothing (map T.pack (prWarnings result)) [output]
              programFiles <- measureCompilerTimingPhase stageTiming OutputMaterialization $ writePreparedArtifacts child [output]
              (productFile,selectedInputs) <- measureCompilerTimingPhase stageTiming CertifySegmentItem $ writeCertifiedSegmentItemProductsWithInputs
                prepared staged child packageTarget
              let turnFile = "turn.cbor"
              writeMeasuredBytes stageTiming (child </> turnFile) turn
              valueFiles <- case worldCellItemInterface correlatedItem of
                Nothing -> pure []
                Just value -> case capturedSessionInterfaceEvidence value of
                  Just (packages,requirements,_) -> do
                    let (_,interface) = capturedSessionInterface value
                    forM_ [("value.hi",interface),("value.hi.packages",packages),("value.hi.requirements",requirements)] $ \(name,bytes) ->
                      writeMeasuredBytes stageTiming (child </> name) bytes
                    pure ["value.hi","value.hi.packages","value.hi.requirements"]
                  Nothing -> fail "world value output lacks its actual package/requirement capture"
              files <- measureCompilerTimingPhase stageTiming OutputHash $ forM (programFiles ++ sidecarFiles ++ [turnFile,productFile] ++ valueFiles) $ \name -> do
                bytes <- BS.readFile (child </> name)
                digest <- evaluate (SHA256.hash bytes)
                pure (name,digest)
              (tag,ownerProof) <- case ownership of
                PublishedTarget -> do
                  ordinalIndex <- stagedOriginalEntryOrdinal staged root
                  pure ("TPCWITEM3",encodeWord64 (fromIntegral ordinalIndex))
                PrivateTarget sourceDigest orphans families inventory -> do
                  programDigest <- maybe (throwIO WorldCellCorrupt) pure
                    (lookup (paTarget output ++ ".prepared.cbor") files)
                  pure ("TPCWPRIVATE2",encodeListLen 5 <> encodeBytes sourceDigest
                    <> encodeBytes programDigest <> encodeInstanceOwners orphans
                    <> encodeInstanceOwners families <> encodeHomeInstances inventory)
              let receipt = toStrictByteString (header 13 tag <> encodeSymbol root
                    <> ownerProof
                    <> encodeListLen 2
                    <> encodeListLen (fromIntegral (length selected)) <> foldMap encodeBoundBinder selected
                    <> encodeListLen (fromIntegral (length itemSignatures))
                    <> foldMap encodeCheckedSignature itemSignatures
                    <> encodeListLen (fromIntegral (length files))
                    <> foldMap (\(name,sha) -> encodeListLen 2 <> text name <> encodeBytes sha) files)
              pure (receipt,selectedInputs)
          writeMeasuredBytes stageTiming (child </> "world-item.cbor") description
          let observation = fmap (\value -> CellExpressionPlan (plannedItemEntry itemPlan)
                (case typedObservationLift value of PureObservation -> ExpressionPure; EffectfulObservation -> ExpressionEffectful)
                (showSDoc (hsc_dflags (prHscEnv result)) (ppr (typedObservationValueType value)))
                (nominalHeadsOfType (typedObservationValueType value))) (typedItemObservation item)
          pure (PreparedWorldCellItem (fromIntegral ordinal,heldWorldCellItemSlot sourceItem,SHA256.hash description) observation,executionInputs)
        -- Actual certification completes before exposing any private item table.
        -- Nothing here adopts a runtime value or updates an actor-current world.
        _ <- measureCompilerTimingPhase stageTiming PublishStageProducts (publishStagedOriginalProducts prepared staged)
        identity <- encodeWorldCellStageIdentity <$> worldStageProductIdentity inputs
        finishStage stageTiming stageDirectory identity (map (plannedItemOrdinal . typedItemPlan) items)
          rendered (map fst preparedItemsWithInputs) [typedPlan] completion pendingProducts
          (concatMap paDependencyTerminals artifacts)
          (Set.unions (map snd preparedItemsWithInputs) `Set.difference`
            Set.fromList (Map.toList producedGenerations))
    prepareDeclaration preparation prior earlierSelected stageDirectory stage = withCompilerTiming WorldStage $ \stageTiming -> do
      let initial = heldWorldCellStagePlan stage
      (ordinal,generation,kind,sourceItem) <- case heldWorldCellStageItems stage of
        [item] -> case heldWorldCellItemSlot item of
          PlannedDeclaration generation -> pure (fromIntegral (heldWorldCellItemOrdinal item),generation,"declaration",item)
          PlannedPrologue generation -> pure (fromIntegral (heldWorldCellItemOrdinal item),generation,"prologue",item)
          _ -> throwIO WorldCellCorrupt
        _ -> throwIO WorldCellCorrupt
      let reserved = sessionModuleString (SessionModule LibMod (Generation generation))
          compile _ = do
            issued <- requireStage preparation
            original <- maybe (throwIO WorldCellCorrupt) pure (heldWorldCellStageOriginal issued)
            completion <- compilePreparedWorldRequest bound (PreparedProducts Nothing)
            pure (original,completion)
      createDirectoryIfMissing True stageDirectory
      (_,(submitted,completion)) <- checkCellInstances compile initial
      withPreparedCompilation completion $ \prepared _ _ _ -> do
        (original,inventory) <- maybe (fail "world declaration lost its actual certified stage inventory") pure
          (preparedCompilationPlannedDeclaration completion)
        unless (plannedModule original == reserved && plannedSource original == plannedSource submitted)
          (throwIO WorldCellCorrupt)
        publicationRoots <- issueDeclarationPublicationRoots prepared inventory >>= either (\reason -> do
          emitWorldAcquisitionRejection "world declaration publication roots" stageDirectory reason
          throwIO WorldCellUnsupported) pure
        inputs <- bindPreparedWorldInputs completion prior
        interfaces <- newPreparedWorldInterfaceArtifacts inputs stageDirectory
        generations <- projectionInputGenerations completion earlierSelected
        -- The private checking binding supplies no executable demand. Publish
        -- the authored interface and its implementation roots, even when empty.
        products <- measureCompilerTimingPhase stageTiming Projection $
          withCompilerTiming WorldProjection $ \projectionTiming -> do
            (_,context) <- projectionBasis projectionTiming prepared (Just inputs) generations scaffoldTargetName [] []
            let roots = DeclarationOutputRoots (Set.toAscList (declarationPublicationBinders publicationRoots))
            originals <- admitCompilationOriginals projectionTiming completion (Just inputs)
              interfaces stageDirectory context roots
            case compilationRootScope originals of
              Left reason -> do
                emitWorldAcquisitionRejection "world declaration native publication" stageDirectory (show reason)
                throwIO WorldCellUnsupported
              Right _ -> pure (compilationProducts originals)
        pendingProducts <- measureCompilerTimingPhase stageTiming StageOriginalProducts $
          stageWorldProducts (worldCellPrepareRowOffer question) offeredFiles interfaces stageDirectory inputs products
        let staged = pendingWorldNative pendingProducts
        certified <- measureCompilerTimingPhase stageTiming PublishStageProducts (publishStagedOriginalProducts prepared staged)
        let (unit,owner) = plannedOriginalOwner inventory
        originalProduct <- case [product | product <- certifiedOriginalProducts certified
            , let (actualUnit,actualOwner,_,_) = moduleProductInput product
            , (T.unpack actualUnit,T.unpack actualOwner) == (unit,owner)] of
          [product] -> pure product
          _ -> fail "world declaration has no unique certified original"
        let (_,_,interfaceBytes,_) = moduleProductInput originalProduct
        local <- maybe (fail "world declaration lacks its captured finalization") pure
          (Map.lookup (unit,owner) (finalizedLocalAdmissions (certifiedFinalizedArtifacts certified)))
        when (isNothing (localFinalizedCore local))
          (fail "world declaration lacks its finalized Core")
        let (iface,_,_) = localFinalizedInterface local
        unless (exactSha256 iface == shaHex interfaceBytes) (throwIO WorldCellCorrupt)
        _ <- either fail pure (admitLocalNativeDeclaration original inventory local)
        publicationInputs <- stagedDeclarationInputReferences prepared staged inventory publicationRoots >>= either (\reason -> do
          emitWorldAcquisitionRejection "world declaration native publication" stageDirectory reason
          throwIO WorldCellUnsupported) pure
        identity <- encodeWorldCellStageIdentity <$> worldStageProductIdentity inputs
        let description = toStrictByteString (encodeListLen 8 <> text "TPCWORIGINAL1"
              <> encodeBytes base <> encodeBytes planDigest <> encodeBytes admission
              <> encodeWord64 ordinal <> encodeWord64 generation
              <> encodeBytes (heldWorldCellItemSourceDigest sourceItem)
              <> encodeListLen 5 <> text kind <> text unit <> text owner
              <> encodeBytes (SHA256.hash interfaceBytes) <> text (renderPlannedDeclarationInventory inventory))
            child = directory </> "item-" ++ show ordinal
        createDirectoryIfMissing True child
        writeMeasuredBytes stageTiming (child </> "world-item.cbor") description
        let item = PreparedWorldCellItem (ordinal,heldWorldCellItemSlot sourceItem,SHA256.hash description) Nothing
        finishStage stageTiming stageDirectory identity [fromIntegral ordinal] (plannedSource original)
          [item] [] completion pendingProducts [] publicationInputs
    finishStage stageTiming stageDirectory identity ordinals rendered preparedItems plans completion pendingProducts terminals executionInputs =
      measureCompilerTimingPhase stageTiming ReceiptProduction $ do
        let staged = pendingWorldNative pendingProducts
        (inputFacts,selection) <- measureCompilerTimingPhase stageTiming CompletionEvidence
          (pendingWorldSourceReceipt pendingProducts)
        let (sourcePath,sourceSha) = worldCellSourceSnapshot inputFacts
            commonWrites = (sourcePath,(sourceSha,Nothing))
              : stagedOriginalOutputFiles staged
        owner <- canonicalizePath directory
        let prefix = addTrailingPathSeparator owner
            relativeOutput (path,(sha,held)) = do
              -- A held file has no physical location to resolve. The writer
              -- normally supplies its path under the canonical stage root.
              relative <- case held of
                Nothing | path == sourcePath, isJust (worldCellResidentSource inputFacts) ->
                  pure (makeRelative owner path)
                Nothing -> makeRelative owner <$> canonicalizePath path
                Just _ | Just name <- stripPrefix prefix path -> pure name
                       | otherwise -> makeRelative owner <$> makeAbsolute path
              unless (not (isAbsolute relative) && not (null relative)
                  && all (`notElem` [".",".."]) (splitDirectories relative) && BS.length sha == 32)
                (throwIO WorldCellCorrupt)
              pure (relative,(sha,held))
        common <- traverse relativeOutput commonWrites
        let (packFile,packDigest) = stagedRowPackReference staged
        (packPath,(packSha,_)) <- relativeOutput (packFile,(packDigest,Nothing))
        let sourceName = makeRelative owner sourcePath
            stageName name = makeRelative owner (stageDirectory </> name)
            fileRef name = case lookup name common of
              Just (sha,Nothing) -> encodeListLen 2 <> text name <> encodeBytes sha
              _ -> error "world source receipt lacks its actual common output"
            importRow (qualifier,name,boot,unit) = encodeListLen 4
              <> text (renderDependencyQualifier qualifier) <> text name <> encodeBool boot <> text unit
            moduleRow ((unit,name,boot),edges) = encodeListLen 4
              <> text unit <> text name <> encodeBool boot
              <> encodeListLen (fromIntegral (length edges)) <> foldMap importRow edges
            sourceEnvelope = toStrictByteString (encodeListLen 12 <> text "TPCWSOURCE8"
              <> encodeBytes base <> encodeBytes planDigest <> encodeBytes admission
              <> identity
              <> fileRef sourceName <> fileRef (stageName "dependencies.cbor") <> fileRef (stageName "module-package-imports.cbor")
              <> encodeListLen (fromIntegral (length (worldCellExactImports inputFacts)))
              <> foldMap moduleRow (worldCellExactImports inputFacts)
              <> selection
              <> encodeBytes (WorldSources.sourceDomain (worldCellSources inputFacts))
              <> encodeListLen (fromIntegral (length (worldCellSourceImportRoles inputFacts)))
              <> foldMap (\(qualifier,name,boot,unit,role) -> encodeListLen 5
                <> text qualifier <> text name <> encodeBool boot <> text unit <> encodeInt role)
                  (worldCellSourceImportRoles inputFacts))
            sourceReceiptName = stageName "world-source.cbor"
        writeMeasuredBytes stageTiming (directory </> sourceReceiptName) sourceEnvelope
        let receiptRef = encodeListLen 2 <> text sourceReceiptName <> encodeBytes (SHA256.hash sourceEnvelope)
            stageReceiptFields = identity
              <> encodeListLen (fromIntegral (length ordinals)) <> foldMap (encodeWord64 . fromIntegral) ordinals
              <> encodeListLen 5 <> receiptRef
              <> fileRef (stageName "module-product-manifest.cbor") <> fileRef (stageName "certified-products.cbor")
              <> encodeListLen 2 <> text packPath <> encodeBytes packSha
              <> encodeListLen 2 <> text sourceName <> encodeInt (worldCellSourceLength inputFacts)
        pure PreparedWorldCellStage
          { preparedWorldStageItems = preparedItems
          , preparedWorldStageSource = rendered
          , preparedWorldStageCompilerInputs = worldCellCompilerInputReferences inputFacts
          , preparedWorldStageExecutionInputs = executionInputs
          , preparedWorldStageRuntimeReferences = []
          , preparedWorldStageDependencyReferences = terminals
          , preparedWorldStageFiles = (sourceReceiptName,(SHA256.hash sourceEnvelope,Nothing)):common
          , preparedWorldStageTypedPlans = plans
          , preparedWorldStageReceiptFields = stageReceiptFields
          , preparedWorldStageCompletion = completion
          , preparedWorldStageProducts = pendingProducts
          }
    rawWorldID [] = BS.empty
    rawWorldID (a:b:rest) = BS.cons (fromIntegral (16 * digitToInt a + digitToInt b)) (rawWorldID rest)
    rawWorldID _ = error "world identity left its admitted shape"

-- Strict byte receipts were already fully consumed by writeFile. Attribute
-- their construction here, without forcing compiler products before publication.
writeMeasuredBytes :: CompilerTiming -> FilePath -> BS.ByteString -> IO ()
writeMeasuredBytes workTiming path bytes =
  measureCompilerTimingPhase workTiming OutputMaterialization $ withBinaryFile path WriteMode $ \output -> do
    encoded <- measureCompilerTimingPhase workTiming OutputEncoding (evaluate bytes)
    countCompilerWork workTiming EncodedBytes (fromIntegral (BS.length encoded))
    measureCompilerTimingPhase workTiming OutputWrite (BS.hPut output encoded)
