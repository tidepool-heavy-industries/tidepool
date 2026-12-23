{-# LANGUAGE GADTs #-}
{-# LANGUAGE OverloadedStrings #-}

-- | Emit the compiler's complete original-product result once. Capture paths
-- belong to the supplied output directory; original source identities and
-- independently admitted candidate/exact evidence remain compiler inputs.
module Tidepool.CompilerProducts
  ( CertifiedOriginalProducts, certifiedOriginalProducts, certifiedFinalizedArtifacts
  , certifiedSourceOriginals, certifiedExecutionSource, writeCertifiedProductsKeeping, retainedOriginalInterfaces, newPreparedOriginalInterfaceArtifacts
  , certifiedRetainedOriginals, PreparedProductContext, prepareOriginalProducts, prepareOriginalProductsWithExecutor
  , requireOriginalExecutableGlobals, retainPreparedPackageTargets
  , writeCertifiedProductsKeepingWithOriginals
  , PendingWorldProducts, stageWorldProducts, pendingWorldNative, pendingWorldSourceReceipt, worldStageProductIdentity
  , CompletedWorldProducts, completeWorldProducts, completedWorldNative, completedWorldPredecessor
  , WorldStageInputs, bindWorldStageInputs, bindWorldStageInputsWithNativeDemand, requireWorldStageInputs, exchangeWorldNativeDemand, worldStagePriorOriginals, withWorldStageBindings, withPreparedWorldStageInputs, withWorldStageCompilation, withWorldStageBasis, newPreparedWorldInterfaceArtifacts
  , StagedOriginalProducts, stagedOriginalEntryOrdinal, stagedFinalizedArtifacts, stagedOriginalOutputFiles, stagedRowPackReference
  , validateStagedNativeInputs, StagedProductFailure(..), stagedOriginalBinders, withStagedOriginalBindings, stagedOriginalReference, validateStagedPriorHomeGroups, withWorldStageInputs, newPreparedOriginalInterfaceArtifactsWithPrior
  , retainTypeInterfaceCaptures, retainedTypeInterfaceBody
  , writeCertifiedSegmentProducts, writeCertifiedSegmentItemProductsWithInputs
  , DeclarationPublicationRoots, issueDeclarationPublicationRoots, declarationPublicationBinders
  , stagedDeclarationInputReferences
  , publishStagedOriginalProducts
  , prepareCompilerProjectionContext, exactProgramProductVersionFromDigest, productVersionFromDigests
  , OriginalProjectionCollector, newOriginalProjectionCollector, observeOriginalProjection
  , prepareOriginalProductsWithCollector
  , prepareOriginalProductsWithCache, prepareOriginalProductsWithCacheAndReuse, prepareOriginalProductsForRoots
  , OriginalProductWorklist, observeOriginalProjectionWithRecovery, prepareOriginalProductsWithWorklist
  , CurrentOriginalInventory, admitCurrentOriginalProducts, preparedCurrentOriginalInventory
  , preparedProductInventory, currentOriginalBinders, currentNativeInventory, currentOriginalHomeIndex
  , currentReconciledOriginalProducts, currentOriginalGroupMetadata, lookupStageGroupMetadata, selectStageGroupMetadata
  ) where

import Tidepool.NameCacheIdentity (NameCacheIdentity, nameCacheIdentity, captureNameCacheIdentity)
import Tidepool.StageNativeInventory
  ( StageNativeInputBasis, TargetOutputRoots(..), requiredOutputRoots, NativeInventoryError(..), basisOriginalBindings, basisOriginalBinders, basisWorldOriginalReferences
  , basisRecoverableCanonicalSource, homeModuleProjectionScope )
import qualified Tidepool.StageNativeInventory.Internal as NativeInventory
import Tidepool.RequestCompletion (finishCompletion)
import Tidepool.CheckedCell (sealCheckedTypeWitness)
import Tidepool.ConstructorIdentity (IssuedConstructor)
import qualified Tidepool.EffectSchema as Effect

import Codec.CBOR.Encoding
import Codec.CBOR.Write (toStrictByteString)
import Tidepool.WorldRowInventory (validateWorldRowSizes, writeWorldRowInventory)
import Control.Applicative ((<|>))
import Control.Exception (Exception, throwIO, evaluate)
import Control.Monad ((>=>), foldM, forM, forM_, unless, when)
import Data.Bits (shiftR)
import Data.List (foldl', partition)
import Data.ByteString qualified as BS
import Data.IORef (newIORef, readIORef, writeIORef, modifyIORef', atomicModifyIORef')
import Data.Map.Strict qualified as Map
import Data.Maybe (mapMaybe, isJust, maybeToList)
import Data.Set qualified as Set
import Data.Text qualified as T
import Data.Text.Encoding qualified as TE
import Data.Word (Word32, Word64)
import GHC.Tc.Types (tcg_mod)
import GHC.Types.Name (Name)
import GHC.Types.Var (Id)
import GHC.Driver.Session (importPaths)
import GHC.Driver.Env (HscEnv, hsc_dflags, hsc_NC, hsc_all_home_unit_ids, hsc_HPT)
import GHC.Unit.Home.ModInfo (HomeModInfo(..), lookupHpt)
import GHC.Unit.Module (Module, ModuleName, moduleName, moduleNameString, moduleUnit, mkModuleName, mkModule)
import GHC.Unit.Module.ModIface (ModIface, mi_module, mi_iface_hash, mi_final_exts, mi_exports, mi_insts)
import GHC.Unit.Types (unitString, unitIdString, stringToUnit, toUnitId)
import Numeric (readHex, showHex)
import System.Directory (canonicalizePath, doesPathExist, makeAbsolute, createDirectoryIfMissing)
import System.FilePath (normalise, (</>), takeDirectory)
import Tidepool.Logging (compilerDiagnostic)
import System.Info qualified as SystemInfo
import System.Mem.StableName (StableName, makeStableName)
import Tidepool.ArtifactBytes (ArtifactBytes, FileOffer, deliverArtifact, writtenArtifact, artifactBytes, artifactSha256, artifactDigestBytes, captureArtifactBytes)
import qualified Crypto.Hash.SHA256 as SHA256
import Tidepool.CertifiedProducts
  ( CertifiedProductKind(..), TargetCertificationContext, PackageDelivery(..), targetPackageDelivery, certifiedStageNativeStore, nativeGlobalWitness, historicalNativeRecords, candidateNativeGlobalWitness, validatePriorNativeInputs, encodeCertifiedOriginalProductsWithPrior, certifiedContextBinders, certifiedBinderInputClosure, certifiedOriginalReference, validatePriorHomeGroups
  , encodeCertifiedItemProductsWithInputs, readyNativeProductSourceSha256
  , bindPackageTargets, packageTargetOwners, issuePackageLinkIndex, historicalHomeGroups
  , PackageLinkIndex, emptyPackageLinkIndex, packageLinkIndexRelation )
import Tidepool.OriginalProductRoots
  ( ReconciledOriginalProducts, reconcileOriginalProducts, PriorHomeGroup )
import Tidepool.DependencyEvidence
import qualified Tidepool.WorldSources as WorldSources
import Tidepool.ExactHydration
  ( OriginalInterfaceArtifacts, ExactIfaceArtifact(..), sameExactInterfaceIdentity, originalInterfaceBody, originalRetainedInterfaceCaptures, newOriginalInterfaceArtifactsWithReader, newOriginalInterfaceArtifactsWithLookup )
import Tidepool.ImportAdmission
  ( compilationScope, compilationExactImports, compilationSource
  , ExactCompilationPublication(..), writeCheckedExactCompilationWithOutputsAndPublication
  )
import Tidepool.ExactScope
  ( WorldOriginalReference, WorldInputFacts, worldInputsProducer, worldInputsProfile, ExactScope , scopeProducerSha256, scopeSemanticSha256, scopeProducts, scopeRecipeOriginals, scopeExecutionOwners, scopeInterfaces, ExactScopeOriginal(..), ExactProduct(..), ExactOriginalGroup(..), scopeValueInterfaces
  , ExactScopeValidationReason(..), revalidateExactScopesAtWithOutputs
  , originalCarrier, scopeHistoricalSourceRequirements, scopeAvailableNativeGroupObservations, scopeActivationPreview, scopeWithholdsNativeBinders
  , acquireWorldPackageRelation, chargeHeldProducts, FreshOutputSeals, freshOutputSealsFromWrites, freshOutputSealFacts, appendFreshOutputSeals, reuseWorldDependencyEncoding, writeWorldSourceSelection
  , ShippedSources, scopeInterfaceToken, canonicalProofInterfaceBody, canonicalProofOriginalBody, CanonicalInterfaceProof, CanonicalInterfaceAdmission(..), captureRecompiledMetadata, originalGroupFromProjected, ExactInterfaceEvidence(..), sameCanonicalCertificate)
import Tidepool.ExecutionEncode
  ( ModuleProductEncoding, moduleProductInput, moduleProductBytes, moduleProductDigest
  , encodeModuleProductInventory )
import Tidepool.ExecutionProjection
  ( ProjectionContext(..), ProjectionError(..), PreparedModuleProducts, OriginalGroupOmission(..)
  , preparedModuleProductGroupMetadata, SettledModuleGroups, settledModuleProductRows, encodeSettledModuleProduct, preparedModuleProductOmissions, resolveTextPackageUnit
  , rawOriginalProductOwner
  , OriginalProjectionCache, newOriginalProjectionCache, originalProjectionRowOwner, originalProjectionRowRetention, projectCachedOriginalHomeModuleProducts
  , lookupCachedOriginalHomeModuleProducts, lookupCachedOriginalWithTops, projectCachedOriginalWithTops
  , rawOriginalProductDemands, SupportSelection, beginSupportSelection, extendSupportSelection, finishSupportSelection
  , rawProjectionObservation, observeRawOriginalGroupWork
  , settleOriginalHomeModuleProducts, settleOriginalHomeModuleProductsWithoutOwners
  , RawModuleProducts, preparedRootIdentity, preparedTargetReferences, extendPrivateHomeIndex
  , PreparedHomeIndex, prepareHomeIndex, indexedHomeNames, indexedHomeModules
  , IndexedOriginal, indexedOriginalModule, indexedOriginalRaw, supportSymbols
  , assembleOriginalProducts, assembleOriginalHomeIndex, forceHomeNames
  , PreparedPackageTarget
  , packageTargetName, packageTargetGroups, packageTargetImports, packageTargetHomeImports, packageTargetPriorHomeImports, packageTargetOriginalImports
  , projectedPackageModule, packageTargetInterfaces
  , projectedPackageInterfaceSha256, projectedPackageDefiningVersion, projectedPackageEncoding )
import Tidepool.DeclarationJoin (authoredDeclarationBinders)
import Tidepool.PlannedDeclaration
  ( PlannedDeclarationInventory, plannedOriginalOwner, plannedInterfaceFingerprint )
import Tidepool.ExecutionSchema
  ( CertifiedGroupFor(..), Architecture(..), Endianness(..), SymbolIdentity(..), TargetDescriptor(..), WireProgram
  , GlobalDecl(..), ProjectedGroup(..), PackageCodeOwner(..) )
import qualified Tidepool.ExecutionSchema as Execution
import Tidepool.ExecutionSource
  ( WorkerExecutionSource(..), SourceRecipeUnavailable(..), ExecutionSourceRecipe(..)
  , ExecutionSourceGraph(..), executionGraphBytes, ExecutionSourceIdentity(..), ExecutionSourceOwner(..)
  , ExecutionSourceFailure(..), executionIdentityKey, issueExecutionSourceRecipe
  , executionSourceInheritedOwners, ExecutionSourceRef(..))
import Tidepool.ExtractUtil (shaHex)
import Tidepool.FinalizedModuleArtifacts
  ( FinalizedModuleArtifacts, captureWithCompletedFinalizations, captureFinalizedModuleTypeInterfaces, finalizedTypeInterfaces
  , materializeFinalizedModuleArtifactsWithOutputs, LocalFinalizedAdmission
  , finalizedLocalAdmissions, localFinalizedCore, localFinalizedInterface, localFinalizedPackageBody, localFinalizedPackageEvidence
  )
import Tidepool.GhcPipeline
  ( WorldProductIdentity, compiledWorldProductIdentity, worldProductIdentityDigests
  , NativeProductProvenance, nativeProductProducer, nativeProductProfile
  , WorldCellRefusal(..), CompiledWorldStage, RecoveryWorkspace, WorldCompilerCompletion, compiledWorldFinalizations, withCompiledWorldStage, withCompiledWorldStageRecovery, withCompiledWorldInputs, withCompiledWorldNativeCoordinates, inheritCompiledWorldCanonicalRecovery, requireSameCompiledWorldStage, finishCompiledWorldStage, worldCompilerCompletionInputs, requireWorldProductInputs
  , PreparedPipelineResult, pprPipelineResult, pprModules, pprFrozenSiblings, pprProductInterfaces, pprFinalizedModules, pprNativeInputBasis
  , preparedJsonSourceOrigins, pprCanonicalOriginalInputs, pprAcquiredCanonicalOriginals, pprPackageSource, pprPackageImports, pprCandidateAdmissions, pprOriginalBindings, pprOriginalReferences, pprAcceptedCandidates, prHscEnv, prShippedSources, prCanonicalInterfaceAdmissions
  , prInjectedSessionInterfaces, prProducedSessionInterfaces, prTargetTcGblEnv, PreparedModuleObserver(..)
  , PreparedModuleCompletionInputs(..), PreparedSourceRoute(..), preparedSourceRoute
  , acquireCompiledWorldSourceUnits, compiledWorldHomeSharing, compiledWorldOriginal
  , acquireCompiledWorldSourceBody, acquireWorldSourceOriginal, worldSourceOriginalFinalization, worldSourceOriginalPackages, capturePreparedSourceOriginals
  , preparedFreshDependencies, preparedExactCompilation
  , preparedCandidateOriginal, preparedCandidateProof, preparedCandidateRoots
  , revalidatePreparedCandidateInputs )
import Tidepool.GhcPipeline (WorldCellInputs, worldCellSingleExecutableStage, worldCellTypeInterfaces, worldCellDependencyBasis
  , worldCellSourceSnapshot, worldCellResidentSource, worldCellSources, worldCellSourceSelection
  , WorldCellInputReference, worldCellInputReferenceBinding, selectWorldCellExecutionInputReferences)
import Tidepool.ModuleCandidates (ModuleCandidate(..), CandidateGroup(..), CandidateGlobal(..), candidateExecutionSources)
import qualified Tidepool.NativeOriginalCensus as Native
import Tidepool.PackageWitness (packageProducts, PackageImportEvidence(..), PackageImportRoot(..))
import Tidepool.PreparedFormatting (resolveFormattingAuthority)
import Tidepool.PreparedJson (JsonAuthority, JsonSourceOrigins, resolveJsonAuthorityWithCompletedSources)
import Tidepool.PreparedTime (resolveTimeAuthority)
import Tidepool.DependencyPlan
  ( requireUnambiguousDependencySymbols, FinalizedSourceDependencies, finalizeSourceDependencies
  , finalizedSourceTerminals, hasSourceTerminals, FrozenDependencyBasis, DependencyTerminal, terminalBinding, NativeOriginalUse, NativeDependencyQuery
  , NativeDependencyReply, exchangeNativeDependencies )
import Tidepool.WorkerServer (NativeDemandExchange, requireNativeDemandOwner)
import Tidepool.PreparedStg
  ( PreparedModule, pmModule, pmSitedSiblings, runPreparedModuleTask
  , HomeSource(PublishedSource), prepareSourceHome, resolvePreparedSiteEnvironment
  , HomeSupport, HomeSharing, HomeWork(..), homeWorkFor, supportPlan, homePlanOwner, homePlanGroupCount
  , FatPreparationUnit(..), pmHomeUnit, newPreparedCanonicalHome, newPreparedExactHome
  , PreparedBodyCache, OriginalLowering(IndependentOriginal), PreparedBodyReuse(..), newPreparedBodyCache, newPreparedOriginalModuleTaskPreparer, newPreparedCanonicalModuleTaskPreparerWithLookup, acquirePreparedModule )
import Tidepool.CompilerExecution (CompilerExecutor, withCompilerExecutor, serialCompilerExecutionGrant, runCompilerWorklistWithAttempt)
import Tidepool.HomeProducts
  ( OriginalVersion, CanonicalOriginalInput, CanonicalOriginalInputs, validateCanonicalOriginalInputs, canonicalOriginalInputAdditions, canonicalOriginalInputEntries, liveOriginalVersion, lookupCanonicalOriginalInput
  , AdmittedFinalizedOriginal, admittedOriginalModule, admitCompiledCanonicalOriginal, CandidateCoreFailure(..)
  , admittedOriginalProof, admittedOriginalInterface, admittedOriginalLocation, originalVersionLookup, originalVersionSeal )
import Tidepool.FinalizedModule (finalizedHomeModInfo)
import Tidepool.Timing
  ( readTimingEnabled, timePhase, timeDetailPhase, timeTaskDetailPhase, TaskAttempt, TaskOwner(..), TaskComponent(..), emitCount
  , ReuseContext, ReuseModule(..), ReuseStage(..), ReuseDecision(..), ReuseReason(..)
  , ReuseVersionKind(..), emitReuse, emitReuseComplete
  , ProjectionObservation, OriginalGroupWork(..), emitOriginalGroupWork )

-- The production worker and original-product fixtures share the compiler
-- profile and native package/type authorities. Callers select only their real
-- root/target and independently admitted host inputs.
prepareCompilerProjectionContext
  :: PreparedPipelineResult -> Map.Map SymbolIdentity Word64 -> Module -> String -> [String]
  -> Maybe JsonAuthority -> IO ProjectionContext
prepareCompilerProjectionContext prepared retainedGenerations owner target auxiliaryRoots hostJsonAuthority = do
  context <- prepareProjectionContextWithCompletedSources
    (prShippedSources (pprPipelineResult prepared))
    (prHscEnv (pprPipelineResult prepared))
    (prCanonicalInterfaceAdmissions (pprPipelineResult prepared))
    retainedGenerations owner target auxiliaryRoots hostJsonAuthority (preparedJsonSourceOrigins prepared)
  pure context {projectionCurrentOriginals = pprOriginalBindings prepared}

prepareProjectionContextWithCompletedSources
  :: ShippedSources -> HscEnv -> Map.Map (String,String) CanonicalInterfaceAdmission -> Map.Map SymbolIdentity Word64 -> Module -> String -> [String]
  -> Maybe JsonAuthority -> Maybe JsonSourceOrigins -> IO ProjectionContext
prepareProjectionContextWithCompletedSources sources environment canonicalInterfaces retainedGenerations owner target auxiliaryRoots hostJsonAuthority origins = do
  timing <- readTimingEnabled
  let symbol occurrence = SymbolIdentity (T.pack (unitString (moduleUnit owner)))
        (T.pack (moduleNameString (moduleName owner))) "value" (T.pack occurrence) Nothing
  formattingAuthority <- timePhase timing "formatting_authority" $ resolveFormattingAuthority sources environment
  timeAuthority <- timePhase timing "time_authority" $ resolveTimeAuthority sources environment
  jsonAuthority <- timePhase timing "json_authority" $ case hostJsonAuthority of
    Just authority -> pure (Just authority)
    Nothing -> resolveJsonAuthorityWithCompletedSources sources environment canonicalInterfaces origins
  textAuthority <- timePhase timing "text_authority" $ resolveTextPackageUnit environment
  (architecture, abi) <- case SystemInfo.arch of
    "x86_64" -> pure (X86_64, "sysv64")
    "aarch64" -> pure (Aarch64, "aapcs64")
    other -> ioError (userError ("prepared execution is not configured for " ++ other))
  pure ProjectionContext
    { projectionProfile = "ghc-9.12-prepared-stg"
    , projectionToolchain = "ghc-9.12.2"
    , projectionTarget = TargetDescriptor architecture LittleEndian 64 64 abi []
    , projectionRetainedGenerations = retainedGenerations
    , projectionCurrentOriginals = Map.empty
    , projectionEntry = symbol target
    , projectionAuxiliaryRoots = map symbol auxiliaryRoots
    , projectionFormattingAuthority = formattingAuthority
    , projectionTimeAuthority = timeAuthority
    , projectionJsonAuthority = jsonAuthority
    , projectionTextUnit = textAuthority
    }

-- Completed native tasks retain their raw projection under the exact compiler
-- object and projection inputs. A differently prepared body or authority falls
-- back to local projection; an owner name alone never supplies cached results.
type OriginalProjectionCollector = OriginalProjectionCache

newOriginalProjectionCollector :: IO OriginalProjectionCollector
newOriginalProjectionCollector = newOriginalProjectionCache

-- The pipeline acquires authorities on its coordinator before tasks start.
-- The returned observer runs inside each admitted native task, then publishes
-- immutable results under a short lock; it does no live Session acquisition.
observeOriginalProjection :: OriginalProjectionCollector
  -> Map.Map SymbolIdentity Word64 -> [String] -> Maybe JsonAuthority
  -> HscEnv -> Map.Map ModuleName ModIface -> Module -> Maybe ExactScope
  -> PreparedModuleCompletionInputs -> IO PreparedModuleObserver
observeOriginalProjection completed retained auxiliaryRoots json
    environment interfaces owner _exact inputs = do
  baseContext <- prepareProjectionContextWithCompletedSources (completionShippedSources inputs) environment
    (completionCanonicalInterfaces inputs) retained owner
    "__original_projection" auxiliaryRoots json (completionJsonSourceOrigins inputs)
  let context = baseContext {projectionCurrentOriginals = basisOriginalBindings (completionNativeInputBasis inputs)}
      observe prepared = do
        _ <- projectCachedOriginalHomeModuleProducts (completionNativeInputBasis inputs) completed environment interfaces context prepared
        pure ()
  pure (PreparedModuleObserver observe (\_ -> pure ()))

data CertifiedOriginalProducts = CertifiedOriginalProducts
  { issuedOriginalProducts :: [ModuleProductEncoding]
  , certifiedSourceCaptures :: Map.Map (String,String) SourceOriginalCapture
  , issuedFinalizedArtifacts :: FinalizedModuleArtifacts
  , issuedExecutionSource :: WorkerExecutionSource
  , issuedRetainedOriginals :: Map.Map (String,String) CanonicalInterfaceProof
  , certifiedTargetContext :: Maybe TargetCertificationContext
  , certifiedNameBindings :: !CertifiedNameBindings
  -- Final output readiness belongs to this certification, not the earlier
  -- interface-only prepared capture. Every publication issues these same facts.
  , certifiedFreshDependencies :: DependencyEvidence
  }

certifiedOriginalProducts :: CertifiedOriginalProducts -> [ModuleProductEncoding]
certifiedOriginalProducts = issuedOriginalProducts

certifiedFinalizedArtifacts :: CertifiedOriginalProducts -> FinalizedModuleArtifacts
certifiedFinalizedArtifacts = issuedFinalizedArtifacts

certifiedExecutionSource :: CertifiedOriginalProducts -> WorkerExecutionSource
certifiedExecutionSource = issuedExecutionSource

certifiedRetainedOriginals :: CertifiedOriginalProducts -> Map.Map (String,String) CanonicalInterfaceProof
certifiedRetainedOriginals = issuedRetainedOriginals

-- The canonical certificate and exact local compiler-object capture are one
-- source-availability owner. Neither claims that native groups were prepared.
data SourceOriginalCapture = SourceOriginalCapture !CanonicalInterfaceProof !LocalFinalizedAdmission

-- Names are valid in their actual compiler NameCache. No Id/details knot or
-- environment is retained by this small native-availability projection.
data StagedProductFailure
  = StagedNameCacheMismatch
  | StagedWorldMismatch
  | CertifiedNameConflict SymbolIdentity SymbolIdentity
  | OriginalAssemblyFailure !ProjectionError
  deriving Show
instance Exception StagedProductFailure

data CertifiedNameBindings = CertifiedNameBindings !NameCacheIdentity
  !(Map.Map Name SymbolIdentity) !(Map.Map Name SymbolIdentity)

mergeOriginalBindings :: Map.Map Name SymbolIdentity -> Map.Map Name SymbolIdentity
  -> IO (Map.Map Name SymbolIdentity)
mergeOriginalBindings initial additions = foldM insertBinding initial (Map.toAscList additions)
  where
    insertBinding known (name,identity) = case Map.lookup name known of
      Just previous | previous /= identity -> throwIO (CertifiedNameConflict previous identity)
      Just _ -> pure known
      Nothing -> pure (Map.insert name identity known)


certifiedSourceOriginals :: CertifiedOriginalProducts -> Map.Map (String,String) CanonicalInterfaceProof
certifiedSourceOriginals = Map.map (\(SourceOriginalCapture proof _) -> proof) . certifiedSourceCaptures

-- Writing products leaves the compiler cursor at the actual compiled stage.
-- Only the terminal seal may advance it, after exact execution/publication
-- inputs and SOURCE decisions have been selected from this operation.
data PendingWorldProducts = PendingWorldProducts !WorldStageInputs !StagedOriginalProducts ![OriginalVersion] !WorldSourceReceipt

-- The selection is issued only after validating this stage's fresh and
-- selected dependencies against the same captured World.
data WorldSourceReceipt = WorldSourceReceipt !WorldSources.VerifiedStageSources !Encoding

pendingWorldNative :: PendingWorldProducts -> StagedOriginalProducts
pendingWorldNative (PendingWorldProducts _ native _ _) = native

pendingWorldSourceReceipt :: PendingWorldProducts -> IO (WorldCellInputs,Encoding)
pendingWorldSourceReceipt (PendingWorldProducts inputs _ _ (WorldSourceReceipt checked selection)) =
  withPreparedWorldStageInputs inputs $ \_ world _ -> do
    unchanged <- WorldSources.recheckGeneratedSource checked
    unless unchanged (throwIO WorldCellUnavailable)
    pure (world,selection)

data CompletedWorldProducts = CompletedWorldProducts !WorldCompilerCompletion !StagedOriginalProducts
  !(Maybe CompletedWorldProducts) !CompletedWorldStageInputs

data CompletedWorldStageInputs = CompletedWorldStageInputs
  !(Set.Set (SymbolIdentity,Word64)) ![WorldCellInputReference] !FinalizedSourceDependencies ![DependencyTerminal]

completedWorldNative :: CompletedWorldProducts -> StagedOriginalProducts
completedWorldNative (CompletedWorldProducts _ native _ _) = native

completedWorldPredecessor :: CompletedWorldProducts -> WorldCompilerCompletion
completedWorldPredecessor (CompletedWorldProducts completion _ _ _) = completion

stageWorldProducts :: [(BS.ByteString,Word64)] -> FileOffer -> OriginalInterfaceArtifacts -> FilePath -> WorldStageInputs
  -> PreparedProductContext -> IO PendingWorldProducts
stageWorldProducts offered files interfaces directory inputs@(WorldStageInputs stage _ _ _ _ _ _) products =
  withPreparedWorldStageInputs inputs $ \prepared _ _ -> do
    case preparedStageInputs products of
      Just (WorldStageInputs issued _ _ _ _ _ _) -> requireSameCompiledWorldStage stage issued
      Nothing -> fail "World certification lacks its bound stage inputs"
    (staged,receipt) <- writeSegmentOutputs offered files
      (importPaths (hsc_dflags (prHscEnv (pprPipelineResult prepared)))) interfaces directory prepared products
    selection <- maybe (throwIO WorldCellCorrupt) pure receipt
    -- The retained admissions include sources carried from an import
    -- prologue even when this stage has no canonical input row for them.
    let versions = mapMaybe (fmap liveOriginalVersion . compiledWorldOriginal stage)
          (Map.elems (preparedRetainedOriginals products))
    pure (PendingWorldProducts inputs staged versions selection)

completeWorldProducts :: PendingWorldProducts -> Set.Set (SymbolIdentity,Word64)
  -> [WorldCellInputReference] -> [DependencyTerminal] -> IO CompletedWorldProducts
completeWorldProducts (PendingWorldProducts inputs@(WorldStageInputs stage prior _ _ _ _ _) staged versions _) needed references native =
  withPreparedWorldStageInputs inputs $ \prepared current _ -> do
    selected <- either throwIO pure (selectWorldCellExecutionInputReferences needed references)
    let basis = worldCellDependencyBasis current
    sources <- finalizeSourceDependencies basis needed
    sourceOutputs <- stagedSourceDependencyOutputs prepared staged basis
    unless (needed `Set.isSubsetOf` Set.fromList
        (map worldCellInputReferenceBinding selected ++ map terminalBinding (finalizedSourceTerminals sources ++ native)))
      (throwIO WorldCellCorrupt)
    let StagedOriginalProducts issued _ _ _ _ = staged
    completed <- finishCompiledWorldStage stage versions sources sourceOutputs
      (certifiedSourceOriginals issued) (certifiedFinalizedArtifacts issued)
    pure (CompletedWorldProducts completed staged prior (CompletedWorldStageInputs needed selected sources native))

-- One persistent map records only actual certified output binders. A later
-- stage indexes its free Names; unrelated predecessor outputs issue no query.
stagedSourceDependencyOutputs :: PreparedPipelineResult -> StagedOriginalProducts
  -> Maybe FrozenDependencyBasis -> IO (Map.Map Name FinalizedSourceDependencies)
stagedSourceDependencyOutputs prepared staged@(StagedOriginalProducts originals _ _ _ _) basis = do
  _ <- stagedOriginalBindings prepared staged
  let CertifiedNameBindings _ _ names = certifiedNameBindings originals
  context <- maybe (fail "World output lacks its native certification context") pure
    (certifiedTargetContext originals)
  -- The current names already intersect certified availability. Without
  -- source terminals, validate the union of their reachable edges once. Keep
  -- every name so an empty selection still shadows an earlier binding.
  if maybe False hasSourceTerminals basis
    then forM names $ \identity -> do
      needed <- either fail pure (certifiedBinderInputClosure context (Set.singleton identity))
      finalizeSourceDependencies basis needed
    else do
      _ <- either fail pure (certifiedBinderInputClosure context (Set.fromList (Map.elems names)))
      empty <- finalizeSourceDependencies basis Set.empty
      pure (empty <$ names)

-- Segment facts remain in memory until the segment's terminal proof succeeds.
-- Item products may borrow the target context without publishing this authority.
data StagedOriginalProducts = StagedOriginalProducts
  CertifiedOriginalProducts FilePath BS.ByteString !StagedOutputFiles !StageInputAdditions

-- Publication checks both semantic files and the physical pack. Only the
-- semantic files enter the common World inventory.
data StagedOutputFiles = StagedOutputFiles
  { stagedSemanticSeals :: !FreshOutputSeals
  , stagedPackSeals :: !FreshOutputSeals
  , stagedPackReference :: !(FilePath,BS.ByteString)
  }

-- Compiler availability survives a stage without implying body demand. Native
-- and local-source certificates stay in the same staged product above.
data StageInputAdditions = StageInputAdditions
  !(Map.Map (String,String) (ExactIfaceArtifact,ArtifactBytes)) !(Maybe CanonicalOriginalInputs)
  !(Map.Map PriorHomeGroup ([IssuedConstructor], [Effect.YieldSite]))

-- One live view binds current compilation and the actual immediate predecessor.
-- Base acquisitions are borrowed; completed stages own only their additions.
data WorldStageInputs = WorldStageInputs !CompiledWorldStage !(Maybe CompletedWorldProducts)
  !(Map.Map Name SymbolIdentity)
  !(Map.Map (String,String) (ExactIfaceArtifact,ArtifactBytes))
  !(Maybe CanonicalOriginalInputs) !(Map.Map Module AdmittedFinalizedOriginal) !(Maybe NativeDemandExchange)

worldStageProductIdentity :: WorldStageInputs -> IO WorldProductIdentity
worldStageProductIdentity (WorldStageInputs stage _ _ _ _ _ _) = compiledWorldProductIdentity stage

bindWorldStageInputs :: CompiledWorldStage -> Maybe CompletedWorldProducts -> IO WorldStageInputs
bindWorldStageInputs stage prior = bindWorldStageInputsWithNativeDemand stage prior Nothing

requireWorldStageInputs :: CompiledWorldStage -> WorldStageInputs -> IO ()
requireWorldStageInputs issued (WorldStageInputs stage _ _ _ _ _ _) =
  requireSameCompiledWorldStage issued stage

bindWorldStageInputsWithNativeDemand :: CompiledWorldStage -> Maybe CompletedWorldProducts
  -> Maybe NativeDemandExchange -> IO WorldStageInputs
bindWorldStageInputsWithNativeDemand stage prior native = withCompiledWorldStage stage $ \prepared completion -> do
  forM_ native $ \exchange -> withCompiledWorldNativeCoordinates stage $ \admission world inputs _ ->
    requireNativeDemandOwner exchange admission world inputs
  requireWorldProductInputs prepared (completedWorldPredecessor <$> prior)
  names <- maybe (pure Map.empty) (stagedOriginalBindings prepared . completedWorldNative) prior
  let current = pprCanonicalOriginalInputs prepared
      inputs = worldCompilerCompletionInputs completion
      captures = Map.fromList [((exactUnit artifact,exactModule artifact),(artifact,body))
        | (artifact,body) <- worldCellTypeInterfaces inputs]
  validateCanonicalOriginalInputs (lookupCompletedCanonical prior) current
  forM_ (Map.toAscList captures) $ \(key,pair) ->
    forM_ (lookupCompletedType prior (pairOwner pair)) $ \old ->
      either fail (const (pure ())) (retainTypeInterfaceCaptures (Map.singleton key old) (Map.singleton key pair))
  pure (WorldStageInputs stage prior names captures current (pprAcquiredCanonicalOriginals prepared) native)

exchangeWorldNativeDemand :: WorldStageInputs -> NativeDependencyQuery -> IO (Map.Map NativeOriginalUse NativeDependencyReply)
exchangeWorldNativeDemand (WorldStageInputs stage _ _ _ _ _ native) query =
  withCompiledWorldNativeCoordinates stage $ \_ _ _ ordinal -> case native of
    Nothing -> throwIO WorldCellUnsupported
    Just exchange -> exchangeNativeDependencies exchange ordinal query

pairOwner :: (ExactIfaceArtifact,ArtifactBytes) -> Module
pairOwner (artifact,_) = mkModule (stringToUnit (exactUnit artifact)) (mkModuleName (exactModule artifact))

worldStagePriorOriginals :: WorldStageInputs -> Maybe StagedOriginalProducts
worldStagePriorOriginals (WorldStageInputs _ prior _ _ _ _ _) = completedWorldNative <$> prior

withPreparedWorldStageInputs :: WorldStageInputs
  -> (PreparedPipelineResult -> WorldCellInputs -> Maybe StagedOriginalProducts -> IO a) -> IO a
withPreparedWorldStageInputs inputs@(WorldStageInputs stage _ _ _ _ _ _) use =
  withCompiledWorldStage stage $ \prepared completion ->
    use prepared (worldCompilerCompletionInputs completion) (worldStagePriorOriginals inputs)

withWorldStageCompilation :: WorldStageInputs
  -> (PreparedPipelineResult -> RecoveryWorkspace -> CompilerExecutor -> IO a) -> IO a
withWorldStageCompilation (WorldStageInputs stage _ _ _ _ _ _) = withCompiledWorldStageRecovery stage

withWorldStageBasis :: WorldStageInputs -> (WorldInputFacts -> IO a) -> IO a
withWorldStageBasis (WorldStageInputs stage _ _ _ _ _ _) = withCompiledWorldInputs stage

withWorldStageBindings :: WorldStageInputs -> ProjectionContext -> IO ProjectionContext
withWorldStageBindings (WorldStageInputs stage _ names _ _ _ _) context = withCompiledWorldStage stage $ \_ _ -> do
  selected <- mergeOriginalBindings (projectionCurrentOriginals context) names
  pure context {projectionCurrentOriginals=selected}

lookupCompletedType :: Maybe CompletedWorldProducts -> Module -> Maybe (ExactIfaceArtifact,ArtifactBytes)
lookupCompletedType Nothing _ = Nothing
lookupCompletedType (Just (CompletedWorldProducts _ staged previous _)) owner =
  Map.lookup (unitString (moduleUnit owner),moduleNameString (moduleName owner)) (stagedTypeInterfaces staged)
    <|> lookupCompletedType previous owner

lookupCompletedCanonical :: Maybe CompletedWorldProducts -> Module -> Maybe CanonicalOriginalInput
lookupCompletedCanonical Nothing _ = Nothing
lookupCompletedCanonical (Just (CompletedWorldProducts _ (StagedOriginalProducts _ _ _ _ (StageInputAdditions _ current _)) previous _)) owner =
  (current >>= (\inputs -> lookupCanonicalOriginalInput inputs owner)) <|> lookupCompletedCanonical previous owner

-- A predecessor retains only its own groups. Different versions of the same
-- module/group elsewhere in the chain neither satisfy nor conflict with demand.
lookupStageGroupMetadata :: WorldStageInputs -> PriorHomeGroup
  -> Either String ([IssuedConstructor], [Effect.YieldSite])
lookupStageGroupMetadata (WorldStageInputs _ prior _ _ _ _ _) =
  selectStageGroupMetadata (predecessorMetadata prior)
  where
    predecessorMetadata Nothing = []
    predecessorMetadata (Just (CompletedWorldProducts _
        (StagedOriginalProducts _ _ _ _ (StageInputAdditions _ _ metadata)) previous _)) =
      metadata : predecessorMetadata previous

-- Pure coordinate selection does not issue stage ownership or native authority.
-- Keep the version in every lookup, including while skipping unrelated stages.
selectStageGroupMetadata :: [Map.Map PriorHomeGroup ([IssuedConstructor], [Effect.YieldSite])]
  -> PriorHomeGroup -> Either String ([IssuedConstructor], [Effect.YieldSite])
selectStageGroupMetadata stages coordinate = maybe
  (Left ("prior original group lacks producer-sealed metadata: " ++ show coordinate)) Right
  (foldr ((<|>) . Map.lookup coordinate) Nothing stages)

lookupStageType :: WorldStageInputs -> Module -> Maybe (ExactIfaceArtifact,ArtifactBytes)
lookupStageType (WorldStageInputs _ prior _ current _ _ _) owner =
  Map.lookup (unitString (moduleUnit owner),moduleNameString (moduleName owner)) current <|> lookupCompletedType prior owner

stagedOriginalEntryOrdinal :: StagedOriginalProducts -> SymbolIdentity -> IO Word32
stagedOriginalEntryOrdinal (StagedOriginalProducts certified _ _ _ _) entry = case
  [Execution.projectedOriginalOrdinal group | original <- certifiedOriginalProducts certified
    , let (unit,owner,_,groups) = moduleProductInput original
    , unit == symbolUnit entry, owner == symbolModule entry
    , group <- groups, entry `elem` Execution.projectedBinders group] of
    [ordinal] -> pure ordinal
    _ -> fail "typed item entry has no unique compiler-issued original group"

stagedFinalizedArtifacts :: StagedOriginalProducts -> FinalizedModuleArtifacts
stagedFinalizedArtifacts (StagedOriginalProducts certified _ _ _ _) = certifiedFinalizedArtifacts certified

stagedOriginalBinders :: StagedOriginalProducts -> Set.Set SymbolIdentity
stagedOriginalBinders (StagedOriginalProducts certified _ _ _ _) =
  maybe Set.empty certifiedContextBinders (certifiedTargetContext certified)

-- The staged owner supplies both the names and their exact native certificate.
-- Availability is not runtime demand and includes the preceding output roots.
stagedOriginalBindings :: PreparedPipelineResult -> StagedOriginalProducts -> IO (Map.Map Name SymbolIdentity)
stagedOriginalBindings prepared (StagedOriginalProducts certified _ _ _ _) = do
  let CertifiedNameBindings names bindings _ = certifiedNameBindings certified
  unless (names == nameCacheIdentity (hsc_NC (prHscEnv (pprPipelineResult prepared))))
    (throwIO StagedNameCacheMismatch)
  unless (case (preparedSourceRoute prepared,certifiedExecutionSource certified) of
      (PreparedWorldSource base domain,WorldExecutionSourceUnavailable oldBase oldDomain _) ->
        base == oldBase && domain == oldDomain
      _ -> False) (throwIO StagedWorldMismatch)
  pure bindings

-- Validation observes an existing certification; it neither admits compiler
-- Names nor issues a replacement stage/certificate.
validateStagedNativeInputs :: StagedOriginalProducts -> StageNativeInputBasis -> IO ()
validateStagedNativeInputs (StagedOriginalProducts certified _ _ _ _) basis =
  case certifiedTargetContext certified of
    Nothing -> throwIO (PriorNativeInputConflict "staged native certification is unavailable")
    Just certification -> validatePriorNativeInputs certification basis >>= either throwIO pure

validateStagedOriginalProducts :: PreparedPipelineResult -> StagedOriginalProducts -> IO ()
validateStagedOriginalProducts prepared staged = do
  _ <- stagedOriginalBindings prepared staged
  pure ()

withStagedOriginalBindings :: PreparedPipelineResult -> Maybe StagedOriginalProducts
  -> ProjectionContext -> IO ProjectionContext
withStagedOriginalBindings _ Nothing context = pure context
withStagedOriginalBindings prepared (Just prior) context = do
  names <- stagedOriginalBindings prepared prior
  selected <- mergeOriginalBindings (projectionCurrentOriginals context) names
  pure context {projectionCurrentOriginals=selected}

stagedOriginalReference :: Maybe StagedOriginalProducts -> SymbolIdentity -> Maybe WorldOriginalReference
stagedOriginalReference prior identity = do
  StagedOriginalProducts certified _ _ _ _ <- prior
  context <- certifiedTargetContext certified
  certifiedOriginalReference context identity

validateStagedPriorHomeGroups :: Maybe StagedOriginalProducts
  -> Map.Map PriorHomeGroup [SymbolIdentity] -> Either String ()
validateStagedPriorHomeGroups prior reached
  | Map.null reached = Right ()
  | otherwise = do
      staged <- maybe (Left "prior HOME package roots lack their completed predecessor") Right prior
      let StagedOriginalProducts previous _ _ _ _ = staged
      previousContext <- maybe (Left "prior HOME package roots lack their certification context") Right
        (certifiedTargetContext previous)
      validatePriorHomeGroups previousContext reached

-- The emitter records each logical member and its delivery. Only the
-- receiver-held bodies carry an explicit length in the common manifest.
stagedOriginalOutputFiles :: StagedOriginalProducts -> [(FilePath,(BS.ByteString,Maybe Word64))]
stagedOriginalOutputFiles (StagedOriginalProducts _ certificate bytes outputs _) =
  (certificate,(SHA256.hash bytes,Nothing)) : freshOutputSealFacts (stagedSemanticSeals outputs)

stagedRowPackReference :: StagedOriginalProducts -> (FilePath,BS.ByteString)
stagedRowPackReference (StagedOriginalProducts _ _ _ outputs _) = stagedPackReference outputs

-- This index retains type bytes, not native group or original authority.
-- Those remain in the same stage's certified TargetCertificationContext.
stagedTypeInterfaces :: StagedOriginalProducts -> Map.Map (String,String) (ExactIfaceArtifact,ArtifactBytes)
stagedTypeInterfaces (StagedOriginalProducts _ _ _ _ (StageInputAdditions interfaces _ _)) = interfaces

-- A relocated view may borrow the already-issued type capture. Preserve its
-- descriptor and compare semantic requirements and owned bytes, rather than
-- treating the new packet's output directory as a new implementation.
retainTypeInterfaceCaptures
  :: Map.Map (String,String) (ExactIfaceArtifact,ArtifactBytes)
  -> Map.Map (String,String) (ExactIfaceArtifact,ArtifactBytes)
  -> Either String (Map.Map (String,String) (ExactIfaceArtifact,ArtifactBytes))
retainTypeInterfaceCaptures previous additions = do
  forM_ (Map.toAscList additions) $ \(key,(artifact,body)) -> do
    unless (key == (exactUnit artifact,exactModule artifact)
        && exactSha256 artifact == artifactSha256 body)
      (Left "type interface capture differs from its owner or body seal")
    forM_ (Map.lookup key previous) $ \(old,oldBody) ->
      unless (sameExactInterfaceIdentity old artifact
          && oldBody == body)
        (Left "type interface capture conflicts with its retained owner")
  pure (Map.union previous additions)

retainedTypeInterfaceBody
  :: Map.Map (String,String) (ExactIfaceArtifact,ArtifactBytes)
  -> ExactIfaceArtifact -> Maybe ArtifactBytes
retainedTypeInterfaceBody retained artifact = do
  (selected,body) <- Map.lookup (exactUnit artifact,exactModule artifact) retained
  if sameExactInterfaceIdentity selected artifact
      && artifactSha256 body == exactSha256 artifact
    then Just body else Nothing

data PreparedProductContext = PreparedProductContext
  { contextProducts :: PreparedModuleProducts
  , preparedNativeInputBasis :: !StageNativeInputBasis
  , preparedRetainedOriginals :: Map.Map Module AdmittedFinalizedOriginal
  , preparedProductIndex :: PreparedHomeIndex
  , preparedPrivateDriver :: Maybe PreparedModule
  , preparedRawProducts :: Maybe [RawModuleProducts]
  , preparedRowCache :: Maybe OriginalProjectionCollector
  , preparedExternalBinders :: Set.Set SymbolIdentity
  , contextAdmittedOriginals :: Maybe CurrentOriginalInventory
  , preparedStageInputs :: Maybe WorldStageInputs
  , preparedPackageOutputs :: !PreparedPackageOutputs
  }

-- Admission can skip finalization only for the inventory issued with this
-- context. Export ordinary readers so callers cannot replace either field.
preparedProductInventory :: PreparedProductContext -> PreparedModuleProducts
preparedProductInventory = contextProducts

preparedCurrentOriginalInventory :: PreparedProductContext -> Maybe CurrentOriginalInventory
preparedCurrentOriginalInventory = contextAdmittedOriginals

data PreparedPackageOutputs = PreparedPackageOutputs
  !(Map.Map (T.Text,T.Text) (FilePath,ArtifactBytes))
  !PackageLinkIndex ![PreparedPackageTarget]

emptyPreparedPackageOutputs :: PreparedPackageOutputs
emptyPreparedPackageOutputs = PreparedPackageOutputs Map.empty emptyPackageLinkIndex []

-- The active stage supplies deployment provenance; the paired projection and
-- its captured interfaces supply code and byte custody. The writer only copies
-- these immutable inputs, never resolves another package path.
retainPreparedPackageTargets :: NativeProductProvenance -> [PreparedPackageTarget]
  -> Map.Map Module ArtifactBytes -> PreparedProductContext -> IO PreparedProductContext
retainPreparedPackageTargets provenance targets captures context = do
  forM_ (preparedStageInputs context) $ \inputs -> withWorldStageBasis inputs $ \basis ->
    unless (nativeProductProducer provenance == worldInputsProducer basis
      && nativeProductProfile provenance == worldInputsProfile basis)
      (throwIO WorldCellCorrupt)
  do
    let producer = nativeProductProducer provenance
        profile = nativeProductProfile provenance
        rowOwner = preparedStageInputs context >> (preparedRowCache context >>= originalProjectionRowOwner)
    unless (BS.length producer == 32 && BS.length profile == 32)
      (fail "package product deployment commitments are malformed")
    inputs <- forM targets $ \target -> do
      -- Each graph has one defining interface per owner. Different targets
      -- may select different bodies, so keep their ordered groups separate.
      forM_ (Map.toAscList (packageTargetInterfaces target)) $ \(owner,seal) -> do
        body <- maybe (fail "package product lacks its captured defining interface") pure
          (Map.lookup owner captures)
        unless (artifactDigestBytes body == seal)
          (fail "package product differs from its captured defining interface")
      pure [(PackageCodeOwner
          (T.pack (unitString (moduleUnit owner))) (T.pack (moduleNameString (moduleName owner)))
          producer profile (projectedPackageInterfaceSha256 group) (projectedPackageDefiningVersion group),
          projectedPackageEncoding group)
        | group <- packageTargetGroups target, let owner = projectedPackageModule group]
    (hit,relation) <- acquireWorldPackageRelation rowOwner inputs
    bound <- either fail pure (bindPackageTargets (map packageTargetName targets) relation)
    forM_ (preparedStageInputs context) $ \_ -> do
      timing <- readTimingEnabled
      emitCount timing "world_package_relation_reused" (if hit then 1 else 0)
    let ownersByTarget = packageTargetOwners bound
    targetRoots <- Map.fromList <$> forM targets (\target -> do
      roots <- mapM (resolveOwner ownersByTarget (packageTargetName target))
        (packageTargetImports target)
      pure (packageTargetName target, roots))
    priorHomeGroups <- Map.fromList <$> forM targets (\target -> do
      let reached = packageTargetPriorHomeImports target
      either fail pure (validateStagedPriorHomeGroups (preparedPriorOriginalProducts context) reached)
      pure (packageTargetName target,reached))
    let homeRows =
          [ ((packageTargetName target, (unit, name, Nothing, ordinal)), identities)
          | target <- targets
          , (unit,name,ordinal, identities) <- packageTargetHomeImports target ]
          ++ [ ((target,coordinate),identities)
             | (target,reached) <- Map.toAscList priorHomeGroups
             , (coordinate,identities) <- Map.toAscList reached ]
          ++ [ ((packageTargetName target,coordinate),identities)
             | target <- targets
             , (coordinate,identities) <- Map.toAscList (historicalHomeGroups target) ]
    homeRoots <- foldM (insertHomeRoot ownersByTarget) Map.empty homeRows
    let expectedHomeRoots = Set.fromList (map fst homeRows)
    unless (Map.keysSet homeRoots == expectedHomeRoots)
      (fail "fresh HOME package roots are incomplete or crossed")
    originalRoots <- Map.fromList . concat <$> forM targets (\target ->
      forM (Map.toAscList (packageTargetOriginalImports target)) $ \((reference,binder), identities) -> do
        unless (identities == Set.toAscList (Set.fromList identities))
          (fail "Original use package identities repeat or are unordered")
        links <- forM identities $ \identity -> do
          occurrence <- resolveOwner ownersByTarget (packageTargetName target) identity
          pure (identity,occurrence)
        pure ((packageTargetName target,reference,binder),links))
    let interfaces = Map.fromList
          [((T.pack (unitString (moduleUnit owner)),T.pack (moduleNameString (moduleName owner))),
            ("package-interfaces" </> artifactSha256 body ++ ".hi",body))
          | (owner,body) <- Map.toAscList captures]
    links <- either fail pure
      (issuePackageLinkIndex bound targetRoots
        homeRoots expectedHomeRoots priorHomeGroups originalRoots)
    pure context {preparedPackageOutputs=PreparedPackageOutputs interfaces links targets}
  where
    insertHomeRoot owners known (key@(target,_), identities) = do
      links <- mapM (resolveOwner owners target) identities
      if Map.member key known
        then fail ("fresh HOME package roots repeat " ++ show key)
        else pure (Map.insert key links known)

    resolveOwner owners target identity = case Map.lookup identity
        (Map.findWithDefault Map.empty target owners) of
      Just occurrence -> pure occurrence
      Nothing -> fail ("target " ++ T.unpack target
        ++ " package import lacks its issued occurrence: " ++ show identity)

withWorldStageInputs :: Maybe WorldStageInputs -> PreparedProductContext -> PreparedProductContext
withWorldStageInputs inputs context = context {preparedStageInputs=inputs}

preparedPriorOriginalProducts :: PreparedProductContext -> Maybe StagedOriginalProducts
preparedPriorOriginalProducts context = preparedStageInputs context >>= worldStagePriorOriginals

-- This owner issues the batch only after original Core, exact interface bytes,
-- and package witnesses have passed the publication checks. The writer consumes
-- these same immutable encodings rather than making a second availability choice.
-- The only issuer encodes SettledModuleGroups together with the corresponding
-- captured interface. A reused donor also returns the current settled groups.
data ObservedOriginalProduct = ObservedOriginalProduct
  { originalProductEncoding :: ModuleProductEncoding
  , originalProductInterface :: !ArtifactBytes
  , originalPackageSidecar :: !ArtifactBytes
  , originalObservation :: Maybe ProjectionObservation
  }

data CurrentOriginalInventory = CurrentOriginalInventory
  { currentOriginalAvailability :: Map.Map (String,String) ProductAvailability
  , currentOriginalProducts :: [ObservedOriginalProduct]
  , currentOriginalFinalized :: FinalizedModuleArtifacts
    -- Kept with these immutable products through item output selection; both
    -- package demand and certification consume this same reconciliation.
  , admittedReconciliation :: ReconciledOriginalProducts
  , currentOriginalMetadata :: Map.Map PriorHomeGroup ([IssuedConstructor], [Effect.YieldSite])
    -- Already admitted native originals are imports, never fresh emitted groups.
  , currentOriginalExternalNames :: Map.Map Name SymbolIdentity
  , admittedNativeInventory :: !NativeInventory.StageNativeInventory
  , admittedHomeIndex :: !PreparedHomeIndex
  }

currentReconciledOriginalProducts :: CurrentOriginalInventory -> ReconciledOriginalProducts
currentReconciledOriginalProducts = admittedReconciliation

currentNativeInventory :: CurrentOriginalInventory -> NativeInventory.StageNativeInventory
currentNativeInventory = admittedNativeInventory

currentOriginalHomeIndex :: CurrentOriginalInventory -> PreparedHomeIndex
currentOriginalHomeIndex = admittedHomeIndex

currentOriginalGroupMetadata :: CurrentOriginalInventory
  -> Map.Map PriorHomeGroup ([IssuedConstructor], [Effect.YieldSite])
currentOriginalGroupMetadata = currentOriginalMetadata

currentOriginalBinders :: CurrentOriginalInventory -> Set.Set SymbolIdentity
currentOriginalBinders inventory = Set.fromList (Map.elems (currentOriginalExternalNames inventory))
  `Set.union` Set.fromList
  [binder | product' <- currentOriginalProducts inventory
    , let (_,_,_,groups) = moduleProductInput (originalProductEncoding product')
    , group <- groups, binder <- projectedBinders group]

admitCurrentOriginalProducts :: OriginalInterfaceArtifacts -> FilePath
  -> PreparedPipelineResult -> PreparedProductContext -> IO PreparedProductContext
admitCurrentOriginalProducts originalInterfaces outDir prepared productContext =
  case preparedCurrentOriginalInventory productContext of
    Just _ -> pure productContext
    Nothing -> do
      timing <- readTimingEnabled
      let environment = prHscEnv (pprPipelineResult prepared)
          freshOwners = freshSourceOwners (preparedFreshDependencies prepared)
          selectedContext = productContext
      finalized <- timeDetailPhase timing "module_products" "capture_finalization" $
        capturePreparedFinalization (preparedStageInputs selectedContext)
          (pmModule <$> preparedPrivateDriver selectedContext) originalInterfaces outDir prepared freshOwners
      let withheld = Set.fromList
            [owner | prepared' <- indexedHomeModules (preparedProductIndex selectedContext)
              , let owner = pmModule prepared'
                    key = (unitString (moduleUnit owner),moduleNameString (moduleName owner))
              , Map.notMember owner (preparedRetainedOriginals selectedContext)
              , maybe False (not . isJust . localFinalizedCore)
                  (Map.lookup key (finalizedLocalAdmissions finalized))]
          admittedContext = case preparedRawProducts selectedContext of
            Nothing -> selectedContext
            Just raw | not (Set.null withheld) -> selectedContext {contextProducts = fst
              (settleOriginalHomeModuleProductsWithoutOwners environment
                (preparedExternalBinders selectedContext) withheld raw)}
            Just _ -> selectedContext
      (availability,admittedRows,publishRowDonors) <- admitModuleProducts originalInterfaces admittedContext
        (finalizedLocalAdmissions finalized) (pprProductInterfaces prepared) (pprPackageImports prepared)
      let (products,selectedGroups) = unzip admittedRows
      when (isJust (preparedStageInputs admittedContext)) $
        validateWorldRowSizes (map originalProductEncoding products)
      reconciled <- either (ioError . userError) pure (reconcileOriginalProducts
        (compilationScope <$> preparedExactCompilation prepared)
        [(T.unpack unit, T.unpack name, map originalGroupFromProjected groups)
          | product <- products, let (unit,name,_,groups) = moduleProductInput (originalProductEncoding product)])
      priorNames <- maybe (pure Map.empty) (stagedOriginalBindings prepared)
        (preparedPriorOriginalProducts productContext)
      externalNames <- mergeOriginalBindings priorNames (pprOriginalBindings prepared)
      groupMetadata <- either (fail . show) pure
        (preparedModuleProductGroupMetadata (preparedProductInventory admittedContext) selectedGroups)
      sealedMetadata <- fmap Map.fromList $ forM groupMetadata $ \(coordinate,(constructors,sites)) -> do
        sealedSites <- forM sites $ \site -> do
          witnesses <- forM (Effect.ysInputTypeWitnesses site) $ \witness ->
            maybe (pure Nothing) (sealCheckedTypeWitness originalInterfaces) witness
          pure site { Effect.ysInputTypeWitnesses = witnesses }
        pure (coordinate,(constructors,sealedSites))
      let homeIndex = preparedProductIndex admittedContext
      nativeInventory <- sealAdmittedNativeInventory prepared admittedContext finalized
        homeIndex products >>= either throwIO pure
      executableIndex <- case preparedPrivateDriver admittedContext of
        Nothing -> pure homeIndex
        Just driver -> do
          unless (isJust (preparedStageInputs admittedContext)
              && pmModule driver == tcg_mod (prTargetTcGblEnv (pprPipelineResult prepared))
              && Map.notMember (pmModule driver) (preparedRetainedOriginals admittedContext)) $
            throwIO WorldCellCorrupt
          either throwIO pure (extendPrivateHomeIndex driver homeIndex)
      publishRowDonors
      let inventory = CurrentOriginalInventory
            { currentOriginalAvailability = availability
            , currentOriginalProducts = products
            , currentOriginalFinalized = finalized
            , admittedReconciliation = reconciled
            , currentOriginalMetadata = sealedMetadata
            , currentOriginalExternalNames = Map.filter (`Set.member` preparedExternalBinders productContext)
                externalNames
            , admittedNativeInventory = nativeInventory
            , admittedHomeIndex = executableIndex
            }
      pure admittedContext {contextAdmittedOriginals = Just inventory}

-- Admission retains the actual payload and borrowed owners. Only its derived
-- namespace index resolves fresh inputs; recorded historical edges keep their
-- exact destination instead of passing through that index again.
sealAdmittedNativeInventory :: PreparedPipelineResult -> PreparedProductContext -> FinalizedModuleArtifacts
  -> PreparedHomeIndex -> [ObservedOriginalProduct]
  -> IO (Either NativeInventoryError NativeInventory.StageNativeInventory)
sealAdmittedNativeInventory prepared context finalized homeIndex products = do
  worldIdentity <- traverse worldStageProductIdentity (preparedStageInputs context)
  let identityDigests = case worldIdentity of
        Just identity -> Just (worldProductIdentityDigests identity)
        Nothing -> fmap (\scope -> (unhexDigest (scopeProducerSha256 scope),unhexDigest (scopeSemanticSha256 scope)))
          (compilationScope <$> preparedExactCompilation prepared)
  keyedExact <- forM exactInputs $ \(scope,product) -> do
    identity <- evaluate scope >>= makeStableName
    pure (identity,scope,product)
  let scopes = foldr (\(identity,scope,_) known ->
        if any ((== identity) . fst) known then known else (identity,scope):known) [] keyedExact
      observations = [(identity,scopeAvailableNativeGroupObservations scope) | (identity,scope) <- scopes]
  pure $ do
    emitted <- traverse (emittedModule identityDigests) products
    forM_ emitted $ \module_ -> when
      (let Execution.ModuleOwnerKey unit name = NativeInventory.emittedModuleOwner module_
       in (unit,name) `Set.member` maybe Set.empty NativeInventory.certifiedNativeModuleOwners prior)
      (Left (NativeInventoryBackingFailure "emitted module already belongs to the certified predecessor"))
    emittedSeeds <- fmap concat $ forM emitted $ \module_ -> do
      let (unit,name,_,groups) = moduleProductInput (NativeInventory.emittedModuleEncoding module_)
      forM groups $ \group -> do
        key <- nativeKey (unit,name,Nothing,fromIntegral (projectedOriginalOrdinal group))
        pure (key,projectedBinders group,NativeInventory.EmittedHomeGroupBacking module_ group)
    candidateSeeds <- fmap concat $ forM candidates $ \admission -> do
      let candidate = NativeInventory.admittedCandidateOriginal admission
      forM (Native.nativeCensusGroupObservations (NativeInventory.admittedCandidateNativeCensus admission)) $ \group -> do
        key <- nativeKey (T.pack (candidateUnit candidate),T.pack (candidateModule candidate),
          Just (T.pack (candidateModuleVersion candidate)),Native.nativeGroupOrdinal group)
        identity <- borrowedIdentity key (T.pack (candidateModuleVersion candidate))
          (T.pack (candidateInterfaceSha256 candidate)) (T.pack (candidateProductSha256 candidate))
        pure (key,Native.nativeGroupBinders group,NativeInventory.CandidateHomeGroupBacking identity admission group)
    exactSeeds <- fmap concat $ forM keyedExact $ \(identity,scope,product) -> do
      observed <- backingResult $ maybe (Left "exact observation lost its admitted scope") id (lookup identity observations)
      groups <- maybe (Left (NativeInventoryBackingFailure "exact observation lost its admitted product")) Right
        (lookup product observed)
      forM groups $ \observedGroup -> do
        let group = Native.nativeGroupExact observedGroup
        key <- nativeKey (T.pack (originalUnit product),T.pack (originalModule product),
          Just (T.pack (originalVersion product)),originalOrdinal group)
        rows <- backingResult $ forM (zip [0..] (Native.nativeGroupGlobals observedGroup)) $ \(index,global) ->
          nativeGlobalWitness scope (originalCarrier product) (originalOrdinal group) index global
        identity <- borrowedIdentity key (T.pack (originalVersion product))
          (T.pack (originalIfaceSha256 product)) (T.pack (originalProductSha256 product))
        pure (key,originalBinders group,NativeInventory.ExactHomeGroupBacking identity scope product group rows)
    historical <- backingResult $ concat <$> traverse (historicalNativeRecords . snd) scopes
    let historicalSeeds =
          [(NativeInventory.borrowedGroupKey identity,certifiedGroupBinders evidence,
            NativeInventory.HistoricalHomeGroupBacking identity (certifiedGroupGlobals evidence))
          | (_,record) <- historical
          , let identity = NativeInventory.certifiedNativeGroupBacking record
                evidence = NativeInventory.certifiedNativeGroupEvidence record]
    priorSeeds <- fmap concat $ forM (maybe [] pure prior) $ \store ->
      forM (Map.toAscList (NativeInventory.certifiedNativeGroups store)) $ \(coordinate,record) -> do
        key <- nativeKey coordinate
        unless (NativeInventory.borrowedGroupKey (NativeInventory.certifiedNativeGroupBacking record) == key)
          (Left (NativeInventoryGroupConflict key))
        pure (key,certifiedGroupBinders (NativeInventory.certifiedNativeGroupEvidence record),
          NativeInventory.PriorHomeGroupBacking store record)
    let currentSeeds = emittedSeeds ++ candidateSeeds ++ exactSeeds
    currentBindings <- foldM (\known (key,binders,_) -> foldM (insertCurrent key) known binders) Map.empty currentSeeds
    priorBindings <- fmap Map.fromList $ forM
      (Map.toAscList (maybe Map.empty NativeInventory.certifiedNativeBinderOwners prior)) $ \(identity,coordinate) ->
        fmap (\key -> (identity,NativeInventory.NativeHomeBinding key)) (nativeKey coordinate)
    bindings <- foldM insertStanding currentBindings (Map.toAscList priorBindings)
    let originalReferences = Map.toAscList (basisWorldOriginalReferences basis)
          ++ Map.toAscList (maybe Map.empty NativeInventory.certifiedNativeReferences prior)
    selected <- foldM (\known (identity,reference) -> insertStanding known (identity,NativeInventory.NativeWorldBinding reference))
      bindings originalReferences
    groups <- foldM (admitGroup selected) Map.empty (historicalSeeds ++ priorSeeds ++ currentSeeds)
    candidateSources <- backingResult $ fmap concat $ forM candidates $ \admission ->
      let census = NativeInventory.admittedCandidateNativeCensus admission
      in Native.nativeCensusSourceRequirements census (Native.nativeCensusGroupObservations census)
    exactSources <- backingResult $ concat <$> traverse (scopeHistoricalSourceRequirements . snd) scopes
    forM_ (candidateSources ++ exactSources) $ \((unit,name,version,iface,native),ordinal,binder) -> do
      key <- nativeKey (T.pack unit,T.pack name,Just (T.pack version),ordinal)
      expected <- borrowedIdentity key (T.pack version) (T.pack iface) (T.pack native)
      destination <- maybe (Left (NativeInventoryMissingGroup key)) Right (Map.lookup key groups)
      unless (binder `elem` NativeInventory.admittedGroupBinders destination)
        (Left (NativeInventoryMissingHomeBinding binder))
      actual <- backingIdentity key (NativeInventory.admittedGroupBacking destination)
      unless (actual == Right expected) (Left (NativeInventoryGroupConflict key))
    forM_ (Map.elems groups) $ \group -> forM_ (NativeInventory.admittedGroupInputs group) $ \row ->
      case Execution.recordedInputOwner row of
        NativeInventory.HomeGroupInput key -> case Map.lookup key groups of
          Just destination | Execution.recordedInputIdentity row `elem` NativeInventory.admittedGroupBinders destination -> Right ()
          _ -> Left (NativeInventoryMissingGroup key)
        _ -> Right ()
    forM_ (Map.toAscList selected) $ \(identity,owner) -> case owner of
      NativeInventory.NativeHomeBinding key -> case Map.lookup key groups of
        Just group | identity `elem` NativeInventory.admittedGroupBinders group -> Right ()
        _ -> Left (NativeInventoryMissingGroup key)
      _ -> Right ()
    pure NativeInventory.StageNativeInventory
      { NativeInventory.inventoryInputBasis = basis
      , NativeInventory.inventoryGroups = groups
      , NativeInventory.inventorySelectedBindings = selected
      , NativeInventory.inventoryCurrentNames = indexedHomeNames homeIndex
      , NativeInventory.inventoryHomeUnits = homeUnits
      , NativeInventory.inventoryNativeModules = Set.fromList
          (map NativeInventory.emittedModuleOwner emitted ++ map moduleKey (Map.keys (NativeInventory.inputBasisImportedModules basis)))
      , NativeInventory.inventoryEmittedModules = emitted
      , NativeInventory.inventoryFinalized = finalized
      }
  where
    env = prHscEnv (pprPipelineResult prepared)
    basis = preparedNativeInputBasis context
    modules = Map.elems (NativeInventory.inputBasisImportedModules basis)
    candidates = [admission | NativeInventory.CandidateNativeModule admission <- modules]
    exactInputs = [(scope,product) | NativeInventory.ExactNativeModule scope product <- modules]
    prior = case preparedPriorOriginalProducts context of
      Just (StagedOriginalProducts certified _ _ _ _) -> certifiedStageNativeStore <$> certifiedTargetContext certified
      Nothing -> Nothing
    homeUnits = Set.map (T.pack . unitIdString) (hsc_all_home_unit_ids env)
    moduleKey owner = Execution.ModuleOwnerKey (T.pack (unitString (moduleUnit owner)))
      (T.pack (moduleNameString (moduleName owner)))
    backingResult = either (Left . NativeInventoryBackingFailure) Right
    shape = either (Left . NativeInventoryCoordinateError) Right
    nativeKey (unit,name,version,ordinal) = Execution.NativeGroupKey (Execution.ModuleOwnerKey unit name)
      <$> traverse (shape . Execution.parseSha256Hex) version <*> shape (Execution.checkedGroupOrdinal ordinal)
    borrowedIdentity key version iface native = NativeInventory.BorrowedBackingIdentity key
      <$> (Just <$> shape (Execution.parseSha256Hex version)) <*> shape (Execution.parseSha256Hex iface)
      <*> shape (Execution.parseSha256Hex native)
    emittedModule identityDigests product = do
      let encoding = originalProductEncoding product
          packages = originalPackageSidecar product
          (unit,name,_,_) = moduleProductInput encoding
          owner = mkModule (stringToUnit (T.unpack unit)) (mkModuleName (T.unpack name))
          retained = Map.lookup owner (preparedRetainedOriginals context)
      let dependencies = preparedFreshDependencies prepared
          readyDependencies = dependencies {dependencyModules =
            [if dependencyModuleUnit node == T.unpack unit && dependencyModuleName node == T.unpack name
                && not (dependencyModuleBoot node) then node {dependencyModuleProduct=ProductReady} else node
            | node <- dependencyModules dependencies]}
      versionBasis <- case (retained,identityDigests) of
        (Nothing,Just (producer,semantic)) -> forM
          (readyNativeProductSourceSha256 readyDependencies (T.unpack unit) (T.unpack name)) $ \source -> do
            digest <- shape (Execution.parseSha256Hex source)
            pure $! NativeInventory.EmittedVersionBasis producer semantic digest
        _ -> pure Nothing
      seals <- NativeInventory.EmittedModuleSeals versionBasis
        <$> shape (Execution.parseSha256Hex (T.pack (artifactSha256 (originalProductInterface product))))
        <*> shape (Execution.parseSha256Hex (T.pack (digestHex (moduleProductDigest encoding))))
        <*> shape (Execution.parseSha256Hex (T.pack (artifactSha256 packages)))
      pure (NativeInventory.AdmittedEmittedModule (Execution.ModuleOwnerKey unit name)
        (if isJust retained then NativeInventory.RecoveredHomeModule else NativeInventory.CurrentHomeModule)
        encoding seals (artifactBytes packages) (admittedOriginalProof <$> retained) (originalObservation product))
    insertCurrent key known identity
      | Map.member identity known = Left (NativeInventoryBinderConflict identity)
      | otherwise = Right (Map.insert identity (NativeInventory.NativeHomeBinding key) known)
    insertStanding known (identity,owner) = case Map.lookup identity known of
      Just previous | previous /= owner -> Left (NativeInventoryBinderConflict identity)
      _ -> Right (Map.insert identity owner known)
    admitGroup selected known (key,binders,backing) = do
      rows <- case backing of
        NativeInventory.EmittedHomeGroupBacking _ group -> do
          raw <- either (Left . NativeInventoryBackingFailure . show) Right (Execution.projectedNativeInputRows group)
          traverse (classify selected) raw
        NativeInventory.CandidateHomeGroupBacking _ _ group ->
          backingResult (traverse candidateNativeGlobalWitness (Native.nativeGroupGlobals group)) >>= traverse recordedWitness
        NativeInventory.ExactHomeGroupBacking _ _ _ _ witnesses -> traverse recordedWitness witnesses
        NativeInventory.HistoricalHomeGroupBacking _ witnesses -> traverse recordedWitness witnesses
        NativeInventory.PriorHomeGroupBacking _ group -> traverse recordedWitness
          (certifiedGroupGlobals (NativeInventory.certifiedNativeGroupEvidence group))
      case Map.lookup key known of
        Just previous -> do
          unless (NativeInventory.admittedGroupBinders previous == binders
            && NativeInventory.admittedGroupInputs previous == rows) (Left (NativeInventoryGroupConflict key))
          before <- backingIdentity key (NativeInventory.admittedGroupBacking previous)
          after <- backingIdentity key backing
          unless (before == after) (Left (NativeInventoryGroupConflict key))
          Right (Map.insert key (NativeInventory.AdmittedHomeGroup key binders rows backing) known)
        Nothing -> Right (Map.insert key (NativeInventory.AdmittedHomeGroup key binders rows backing) known)
    backingIdentity _ (NativeInventory.EmittedHomeGroupBacking module_ _) =
      Right (Left (NativeInventory.emittedModuleOwner module_,NativeInventory.emittedModuleSeals module_))
    backingIdentity _ (NativeInventory.CandidateHomeGroupBacking identity _ _) = Right (Right identity)
    backingIdentity _ (NativeInventory.ExactHomeGroupBacking identity _ _ _ _) = Right (Right identity)
    backingIdentity _ (NativeInventory.HistoricalHomeGroupBacking identity _) = Right (Right identity)
    backingIdentity _ (NativeInventory.PriorHomeGroupBacking _ group) =
      Right (Right (NativeInventory.certifiedNativeGroupBacking group))
    classify selected row = traverse resolve row
      where
        identity = Execution.recordedInputIdentity row
        resolve original = case original of
          Just generation -> Right (NativeInventory.RetainedGenerationInput generation)
          Nothing -> case Map.lookup identity selected of
            Just (NativeInventory.NativeHomeBinding key) -> Right (NativeInventory.HomeGroupInput key)
            Just (NativeInventory.NativeWorldBinding reference) -> Right (NativeInventory.WorldOriginalInput reference)
            Nothing | symbolUnit identity `Set.member` homeUnits -> Left (NativeInventoryMissingHomeBinding identity)
            Nothing -> Right (NativeInventory.ExternalPackageInput NativeInventory.UnresolvedPackageDemand)
    recordedWitness = traverse restore
    restore owner = case owner of
      Execution.SourceOwner unit name version ordinal -> NativeInventory.HomeGroupInput <$> nativeKey (unit,name,version,ordinal)
      Execution.RetainedOwner generation -> Right (NativeInventory.RetainedGenerationInput (Execution.Generation generation))
      Execution.OriginalBindingOwner reference -> Right (NativeInventory.WorldOriginalInput reference)
      Execution.PackageOwner unit name seal -> NativeInventory.ExternalPackageInput . NativeInventory.CertifiedPackageEvidence
        . NativeInventory.CertifiedPackageOwner (Execution.ModuleOwnerKey unit name) <$> shape (Execution.parseSha256Hex seal)

capturePreparedFinalization :: Maybe WorldStageInputs -> Maybe Module -> OriginalInterfaceArtifacts -> FilePath
  -> PreparedPipelineResult -> Set.Set (String,String) -> IO FinalizedModuleArtifacts
capturePreparedFinalization inputs private originals directory prepared freshOwners = do
  let environment = prHscEnv (pprPipelineResult prepared)
      allFinalized = case private of
        Nothing -> pprFinalizedModules prepared
        Just owner -> Map.filter ((/=owner) . mi_module . hm_iface . finalizedHomeModInfo)
          (pprFinalizedModules prepared)
      evidence = preparedFreshDependencies prepared
      fresh = Map.filter (\original ->
        let owner = mi_module (hm_iface (finalizedHomeModInfo original))
            (unit,name) = (unitString (moduleUnit owner),moduleNameString (moduleName owner))
        in (unit,name) `Set.member` freshOwners) allFinalized
  completed <- case inputs of
    Just (WorldStageInputs stage _ _ _ _ _ _) -> compiledWorldFinalizations stage
    Nothing -> pure Map.empty
  captured <- captureWithCompletedFinalizations completed originals environment fresh
    (pprPackageImports prepared) evidence directory
  captureFinalizedModuleTypeInterfaces originals environment (Map.difference allFinalized fresh) captured

-- Source qualification precedes native product availability. In particular,
-- an actual fresh module begins as ProductInterfaceOnly until this publisher
-- admits its original groups; ProductReady cannot be a source-role premise.
freshSourceOwners :: DependencyEvidence -> Set.Set (String,String)
freshSourceOwners evidence = Set.fromList
  [ (dependencyModuleUnit node,dependencyModuleName node)
  | node <- dependencyModules evidence
  , not (dependencyModuleBoot node)
  , let path = dependencyModuleSource node
  , not (null path), path `Set.member` paths ]
  where
    paths = Set.fromList (map dependencySourcePath (dependencySources evidence))


-- Final emitted home imports need a native original group. A retained
-- generation already supplies its implementation; a canonical interface
-- alone does not. Check after recovery's package-root fixed point, when the
-- selected executable globals are known, rather than rejecting unused owners.
requireOriginalExecutableGlobals
  :: HscEnv -> Set.Set SymbolIdentity -> [GlobalDecl]
  -> Either ProjectionError ()
requireOriginalExecutableGlobals env available globals =
  if Set.null unavailable then Right ()
    else Left (UnavailableOriginalHomeDependencies (Set.toAscList unavailable))
  where
    unavailable = Set.fromList
      [identity | global <- globals, globalRequiredGeneration global == Nothing
        , let identity = globalIdentity global
        , toUnitId (stringToUnit (T.unpack (symbolUnit identity)))
            `Set.member` hsc_all_home_unit_ids env
        , identity `Set.notMember` available]

-- Close emitted original home globals before adjudicating unavailable owners.
-- Each defining owner is prepared once from its admitted complete Core pair.
prepareOriginalProducts
  :: StageNativeInputBasis -> HscEnv -> Maybe ExactScope -> Map.Map ModuleName ModIface -> ProjectionContext
  -> Set.Set SymbolIdentity -> [PreparedModule]
  -> IO ([PreparedModule], PreparedProductContext)
prepareOriginalProducts basis env exact interfaces context external initial =
  (withCompilerExecutor (const (pure ())) serialCompilerExecutionGrant >=> finishCompletion) $ \executor ->
    prepareOriginalProductsWithExecutor basis executor env exact interfaces context external initial

prepareOriginalProductsWithExecutor
  :: StageNativeInputBasis -> CompilerExecutor -> HscEnv -> Maybe ExactScope -> Map.Map ModuleName ModIface
  -> ProjectionContext -> Set.Set SymbolIdentity -> [PreparedModule]
  -> IO ([PreparedModule], PreparedProductContext)
prepareOriginalProductsWithExecutor basis = prepareOriginalProductsUsingCollector basis Nothing Nothing

prepareOriginalProductsWithCollector
  :: StageNativeInputBasis -> OriginalProjectionCollector -> CompilerExecutor -> HscEnv -> Maybe ExactScope
  -> Map.Map ModuleName ModIface -> ProjectionContext -> Set.Set SymbolIdentity -> [PreparedModule]
  -> IO ([PreparedModule], PreparedProductContext)
prepareOriginalProductsWithCollector basis collector = prepareOriginalProductsUsingCollector basis (Just collector) Nothing

-- Production compilation supplies its completed universe's body cache. The
-- serial adapters above keep an isolated cache for standalone fixture calls.
prepareOriginalProductsWithCache
  :: StageNativeInputBasis -> PreparedBodyCache -> Maybe OriginalProjectionCollector -> CompilerExecutor
  -> HscEnv -> Maybe ExactScope -> Map.Map ModuleName ModIface -> ProjectionContext
  -> Set.Set SymbolIdentity -> [PreparedModule] -> IO ([PreparedModule],PreparedProductContext)
prepareOriginalProductsWithCache basis cache collector executor = prepareOriginalProductsWithCacheAndReuse basis Nothing cache collector executor Nothing

-- The fallback retains the issuing compile cycle. Its worklist finish owns
-- the body/recovery/projection terminals, just as an acquired observer does.
prepareOriginalProductsWithCacheAndReuse
  :: StageNativeInputBasis -> Maybe ReuseContext -> PreparedBodyCache -> Maybe OriginalProjectionCollector -> CompilerExecutor
  -> Maybe WorldStageInputs -> HscEnv -> Maybe ExactScope -> Map.Map ModuleName ModIface -> ProjectionContext
  -> Set.Set SymbolIdentity -> [PreparedModule] -> IO ([PreparedModule],PreparedProductContext)
prepareOriginalProductsWithCacheAndReuse = prepareOriginalProductsForRoots Nothing

prepareOriginalProductsForRoots
  :: Maybe (TargetOutputRoots,HomeSharing) -> StageNativeInputBasis -> Maybe ReuseContext -> PreparedBodyCache -> Maybe OriginalProjectionCollector -> CompilerExecutor
  -> Maybe WorldStageInputs -> HscEnv -> Maybe ExactScope -> Map.Map ModuleName ModIface -> ProjectionContext
  -> Set.Set SymbolIdentity -> [PreparedModule] -> IO ([PreparedModule],PreparedProductContext)
prepareOriginalProductsForRoots roots basis reuse cache collector executor sourceInputs =
  prepareOriginalProductsUsingCollectorWithReuse roots basis collector (Just cache) executor reuse sourceInputs
    (case sourceInputs of Just (WorldStageInputs _ _ _ _ _ acquired _) -> acquired; Nothing -> Map.empty)

-- Only a closed executable can consume partial coverage. World draws
-- components from current and canonical HOME sources. Preview draws them
-- from exact inputs. Other owners retain their complete publication contract.
data SupportDemand = CompleteSupport | WorldExecutable !HomeSharing | ActivationExecutable !HomeSharing

data BodyPlan
  = WholeBody !PreparedBodyReuse !(IO (PreparedModule,IO ()))
  | SelectedBody !HomeSupport

-- A deferred source has its own issuer and no recovered admission.
data AcquiredSupport = AcquiredSupport !(Maybe AdmittedFinalizedOriginal) !BodyPlan

-- A component has one task from its first incoming edge until completion.
-- Later edges extend the pending set or the returned projection directly.
data UnitDemand
  = PendingUnit !(Set.Set SymbolIdentity)
  | ProjectingUnit !SupportSelection

data OwnerDemand
  = NoSupport
  | WholeSupport
  | Selecting !HomeSupport !(Maybe ReuseModule)
      !(Map.Map SymbolIdentity FatPreparationUnit) !(Map.Map FatPreparationUnit UnitDemand)

data OriginalCompletion
  = ProjectedOriginal !IndexedOriginal !(IO ())
  | PreparedSupport !FatPreparationUnit !PreparedModule !SupportSelection

-- The coordinator owns incorporation and demand discovery. Workers publish
-- only immutable raw leaves through the existing projection cache. This driver
-- lives for one compiler result; completed body/raw nodes live in its universe.
data OriginalProductWorklist = OriginalProductWorklist
  { worklistStart :: Maybe (Set.Set SymbolIdentity) -> [PreparedModule] -> IO ()
  , worklistObserve :: PreparedModule -> IO ()
  , worklistComplete :: PreparedModule -> IO ()
  , worklistFinish :: IO ([PreparedModule],PreparedProductContext)
  , worklistMatches :: HscEnv -> Maybe ExactScope -> Map.Map ModuleName ModIface -> ProjectionContext
      -> Set.Set SymbolIdentity -> [PreparedModule] -> IO Bool
  , worklistFallback :: HscEnv -> Maybe ExactScope -> Map.Map ModuleName ModIface
      -> ProjectionContext -> Set.Set SymbolIdentity -> [PreparedModule]
      -> IO ([PreparedModule],PreparedProductContext)
  }

observeOriginalProjectionWithRecovery :: OriginalProjectionCollector -> PreparedBodyCache
  -> CompilerExecutor -> Map.Map SymbolIdentity Word64 -> [String] -> Maybe JsonAuthority
  -> HscEnv -> Map.Map ModuleName ModIface -> Module -> Maybe ExactScope
  -> PreparedModuleCompletionInputs -> IO (PreparedModuleObserver,OriginalProductWorklist)
observeOriginalProjectionWithRecovery collector cache executor retained auxiliaryRoots json
    env interfaces owner exact inputs = do
  baseContext <- prepareProjectionContextWithCompletedSources (completionShippedSources inputs) env
    (completionCanonicalInterfaces inputs) retained owner
    "__original_projection" auxiliaryRoots json (completionJsonSourceOrigins inputs)
  let context = baseContext {projectionCurrentOriginals = basisOriginalBindings (completionNativeInputBasis inputs)}
  worklist <- newOriginalProductWorklist CompleteSupport (completionNativeInputBasis inputs) collector cache executor (Just (completionReuseContext inputs)) env exact interfaces context
    (basisOriginalBinders (completionNativeInputBasis inputs)) (completionSourceOwners inputs) (completionSiblings inputs) Nothing
    (completionAcquiredCanonicalOriginals inputs)
  pure (PreparedModuleObserver (worklistObserve worklist) (worklistComplete worklist),worklist)

-- A later target may add relevant generations or host authority. Adoption
-- requires the same physical source modules and their relevant raw inputs;
-- otherwise completed immutable cache nodes seed a fresh exact worklist.
prepareOriginalProductsWithWorklist :: OriginalProductWorklist
  -> HscEnv -> Maybe ExactScope -> Map.Map ModuleName ModIface -> ProjectionContext
  -> Set.Set SymbolIdentity -> [PreparedModule] -> IO ([PreparedModule],PreparedProductContext)
prepareOriginalProductsWithWorklist worklist env exact interfaces context external initial = do
  accepted <- worklistMatches worklist env exact interfaces context external initial
  if accepted then worklistFinish worklist
    else worklistFallback worklist env exact interfaces context external initial

prepareOriginalProductsUsingCollector
  :: StageNativeInputBasis -> Maybe OriginalProjectionCollector -> Maybe PreparedBodyCache -> CompilerExecutor -> HscEnv -> Maybe ExactScope
  -> Map.Map ModuleName ModIface -> ProjectionContext -> Set.Set SymbolIdentity -> [PreparedModule]
  -> IO ([PreparedModule], PreparedProductContext)
prepareOriginalProductsUsingCollector basis collector stable executor =
  prepareOriginalProductsUsingCollectorWithReuse Nothing basis collector stable executor Nothing Nothing Map.empty

prepareOriginalProductsUsingCollectorWithReuse
  :: Maybe (TargetOutputRoots,HomeSharing) -> StageNativeInputBasis -> Maybe OriginalProjectionCollector -> Maybe PreparedBodyCache -> CompilerExecutor
  -> Maybe ReuseContext -> Maybe WorldStageInputs
  -> Map.Map Module AdmittedFinalizedOriginal
  -> HscEnv -> Maybe ExactScope -> Map.Map ModuleName ModIface
  -> ProjectionContext -> Set.Set SymbolIdentity -> [PreparedModule]
  -> IO ([PreparedModule],PreparedProductContext)
prepareOriginalProductsUsingCollectorWithReuse request basis collector stable executor reuse sourceInputs acquired env exact interfaces context external initial = do
  let roots = fst <$> request
  cache <- maybe newPreparedBodyCache pure stable
  completedRaw <- maybe newOriginalProjectionCache pure collector
  siblings <- case sourceInputs of
    Nothing -> pure (Map.unions (map pmSitedSiblings initial))
    Just inputs -> withPreparedWorldStageInputs inputs $ \prepared _ _ -> pure (pprFrozenSiblings prepared)
  -- A private driver contributes executable code, never HOME products. Seed
  -- support acquisition from the actual external edges of every requested
  -- entry, including references reached through unexported local helpers.
  let private demand = do
        inputs <- maybe (throwIO WorldCellCorrupt) pure sourceInputs
        owner <- withPreparedWorldStageInputs inputs $ \prepared _ _ ->
          pure (tcg_mod (prTargetTcGblEnv (pprPipelineResult prepared)))
        _ <- either throwIO pure (homeModuleProjectionScope basis owner)
        case partition ((==owner) . pmModule) initial of
          ([driver],rest) | Map.notMember owner acquired ->
            pure (Just driver,rest,Just (demand driver))
          _ -> throwIO WorldCellCorrupt
  (driver,originals,demands) <- case roots of
    Just (PrivateExecutableOutputRoots entry additional auxiliaries)
      | entry == projectionEntry context ->
          private $ \prepared -> Set.fromList (map preparedRootIdentity (preparedTargetReferences
            context {projectionAuxiliaryRoots = additional ++ auxiliaries} [prepared]))
      | otherwise -> throwIO WorldCellCorrupt
    Just PrivateCheckedOnlyOutputRoots -> private (const Set.empty)
    _ -> pure (Nothing,initial,Set.fromList . requiredOutputRoots <$> roots)
  demand <- case sourceInputs of
    Just inputs@(WorldStageInputs stage _ _ _ _ _ _) -> withPreparedWorldStageInputs inputs $ \_ facts _ ->
      if worldCellSingleExecutableStage facts then WorldExecutable <$> compiledWorldHomeSharing stage
        else pure CompleteSupport
    Nothing
      | Just (ExecutableOutputRoots entry [] _,sharing) <- request
      , entry == projectionEntry context
      , Just _ <- exact >>= scopeActivationPreview -> pure (ActivationExecutable sharing)
      | otherwise -> pure CompleteSupport
  worklist <- newOriginalProductWorklist demand basis completedRaw cache executor reuse env exact interfaces context external
    (Set.fromList (map pmModule originals)) siblings sourceInputs acquired
  worklistStart worklist demands originals
  (modules,products) <- worklistFinish worklist
  pure (modules,products {preparedPrivateDriver = driver})

newOriginalProductWorklist :: SupportDemand -> StageNativeInputBasis -> OriginalProjectionCollector -> PreparedBodyCache -> CompilerExecutor
  -> Maybe ReuseContext -> HscEnv -> Maybe ExactScope -> Map.Map ModuleName ModIface -> ProjectionContext
  -> Set.Set SymbolIdentity -> Set.Set Module -> Map.Map String Id
  -> Maybe WorldStageInputs
  -> Map.Map Module AdmittedFinalizedOriginal -> IO OriginalProductWorklist
newOriginalProductWorklist demand pipelineBasis completedRaw cache executor reuse env exact interfaces context external sourceOwners frozenSiblings sourceInputs acquired = do
  nativeBasis <- maybe (pure pipelineBasis) (admitPriorNative pipelineBasis) sourceInputs
  basis <- foldM admitCanonical nativeBasis (maybe [] stageCanonicalInputs sourceInputs)
  timing <- readTimingEnabled
  workRef <- newIORef (0 :: Integer,0 :: Integer)
  reuseRef <- newIORef Map.empty
  reportedRef <- newIORef False
  originalPreparerRef <- newIORef Nothing
  modulesRef <- newIORef Map.empty
  admittedRef <- newIORef acquired
  let extendInterfaces owner original = Map.insertWith (\_ previous -> previous) (moduleName owner)
        (hm_iface (finalizedHomeModInfo (admittedOriginalModule original)))
  selectedRef <- newIORef (Map.foldrWithKey extendInterfaces interfaces acquired)
  supportRef <- newIORef Map.empty
  siblingsRef <- newIORef frozenSiblings
  let lookupCanonical = basisRecoverableCanonicalSource basis
      completeCanonical = newPreparedCanonicalModuleTaskPreparerWithLookup env cache lookupCanonical $ \receiver version ->
        case sourceInputs of
          Nothing -> pure IndependentOriginal
          Just (WorldStageInputs stage _ _ _ _ _ _) -> inheritCompiledWorldCanonicalRecovery stage receiver version
      whole (original,observation,task) = AcquiredSupport (Just original) (WholeBody observation $ do
        prepared <- runPreparedModuleTask task
        pure (prepared,pure ()))
      units (original,support) = AcquiredSupport (Just original) (SelectedBody support)
      withBodies wrap prepare siblings owner = fmap wrap <$> prepare siblings owner
  canonicalPreparer <- case demand of
    WorldExecutable sharing -> do
      prepare <- newPreparedCanonicalHome env cache sharing lookupCanonical
      pure $ \siblings owner -> if Map.member owner acquired
        then completeCanonical >>= \complete -> withBodies whole complete siblings owner
        else do
          result <- withBodies units prepare siblings owner
          forM_ result $ \_ -> emitCount timing "world.cell.canonical_body_acquisitions" 1
          pure result
    _ -> withBodies whole <$> completeCanonical
  let canonicalVersion = maybe (const Nothing) originalVersionLookup exact
      ownerVersion selected owner =
        let unit = unitString (moduleUnit owner)
            name = moduleNameString (moduleName owner)
        in case canonicalVersion owner of
          Just version -> Just (ReuseModule unit name CanonicalSeal (originalVersionSeal version))
          Nothing -> case Map.lookup (moduleName owner) selected of
            Just iface | mi_module iface == owner ->
              Just (ReuseModule unit name InterfaceFingerprint (show (mi_iface_hash (mi_final_exts iface))))
            _ -> Nothing
      report stage decision reason owner bytes = forM_ reuse $ \identity ->
        emitReuse timing identity stage decision reason owner 1 bytes
      -- Check withheld inputs on every new demand, even when an earlier
      -- group from this exact owner was intentionally left unresolved.
      withheld owner missing
        | ActivationExecutable{} <- demand
        , Just (NativeInventory.ExactNativeModule scope product) <-
            Map.lookup owner (NativeInventory.inputBasisImportedModules basis)
        = scopeWithholdsNativeBinders scope (originalCarrier product) missing
        | otherwise = False
      acquireOriginal owner producer missing = do
        _ <- either throwIO pure (homeModuleProjectionScope basis owner)
        local <- case sourceInputs of
          Just (WorldStageInputs stage _ _ _ _ _ _) -> case demand of
            WorldExecutable sharing | Map.notMember owner acquired ->
              fmap SelectedBody <$> acquireCompiledWorldSourceUnits stage cache sharing owner
            _ -> fmap (uncurry WholeBody) <$> acquireCompiledWorldSourceBody stage owner
          Nothing -> pure Nothing
        case local of
          Just body -> do
            emitCount timing "world.cell.deferred_source_acquisitions" 1
            pure (Just (AcquiredSupport Nothing body))
          Nothing -> do
            siblings <- readIORef siblingsRef
            case lookupCanonical owner of
              Just _ -> canonicalPreparer siblings owner
              Nothing -> acquirePrior siblings owner producer missing
      acquirePrior siblings owner producer missing = do
        local <- case sourceInputs of
          Nothing -> pure Nothing
          Just inputs@(WorldStageInputs stage _ _ _ _ _ _) -> withPreparedWorldStageInputs inputs $ \prepared _ prior -> case prior of
            Nothing -> pure Nothing
            Just (StagedOriginalProducts certified _ _ _ _) -> case Map.lookup
                (unitString (moduleUnit owner),moduleNameString (moduleName owner))
                (certifiedSourceCaptures certified) of
              Nothing -> pure Nothing
              Just (SourceOriginalCapture proof capture) -> do
                acquired <- acquireWorldSourceOriginal prepared owner capture
                traverse (\original -> do
                  captured <- captureRecompiledMetadata proof
                  admitted <- admitCompiledCanonicalOriginal env captured
                    (worldSourceOriginalFinalization original) (worldSourceOriginalPackages original)
                  pure (stage,admitted)) acquired
        case local of
          Nothing -> acquireExact siblings owner producer missing
          Just (stage,original) -> do
            -- This captured source passed the same canonical admission as
            -- current Core. A prior native owner cannot enter acquireOriginal.
            let location = admittedOriginalLocation original
                source = admittedOriginalModule original
            emitCount timing "world.cell.prior_source_preparations" 1
            case demand of
              WorldExecutable sharing -> do
                live <- maybe (throwIO WorldCellCorrupt) pure (compiledWorldOriginal stage original)
                sites <- resolvePreparedSiteEnvironment env
                support <- prepareSourceHome sites env location siblings cache sharing (PublishedSource live)
                pure (Just (units (original,support)))
              _ -> do
                task <- acquirePreparedModule env location siblings source
                pure (Just (whole (original,PreparedBodyMiss,task)))
      acquireExact siblings owner producer missing = case exact of
        Nothing -> pure Nothing
        Just scope -> do
          when (any (\original -> (originalUnit original,originalModule original) ==
              (unitString (moduleUnit owner),moduleNameString (moduleName owner))) (scopeProducts scope))
            (fail ("required binder is absent from the admitted original native census: "
              ++ show (unitString (moduleUnit owner),moduleNameString (moduleName owner))
              ++ "; producing module: "
              ++ show (unitString (moduleUnit producer),moduleNameString (moduleName producer))
              ++ "; missing binders: " ++ show (Set.toAscList missing)))
          existing <- readIORef originalPreparerRef
          prepare <- case existing of
            Just ready -> pure ready
            Nothing -> do
              ready <- case demand of
                ActivationExecutable sharing -> withBodies units <$> newPreparedExactHome env cache sharing scope
                _ -> withBodies whole <$> newPreparedOriginalModuleTaskPreparer env cache scope
              writeIORef originalPreparerRef (Just ready)
              -- Scope admission is real work, shared by every later owner in
              -- this worklist. Already advertised native originals need none.
              report OriginalRecovery ReuseWork Recovery Nothing Nothing
              pure ready
          prepare siblings owner
      versionStamp (Just (ReuseModule _ _ _ stamp)) = Just stamp
      versionStamp Nothing = Nothing
      lower selected prepared = do
        let version = ownerVersion selected (pmModule prepared)
        (hit,result) <- timeTaskDetailPhase timing "prepared_graph" "raw_projection_task_service" reuse Nothing
          (TaskOwner (pmModule prepared) (versionStamp version) Nothing WholeModuleTask) $
          projectCachedOriginalWithTops basis completedRaw env selected context prepared
        observeRow hit result
        record version hit
        pure result
      observeRow hit result = observeRawOriginalGroupWork timing reuse
        (if hit then RawProjectionReused else RawProjectionAcquired) (indexedOriginalRaw result)
      record version hit = do
        report RawProjection (if hit then ReuseHit else ReuseMiss)
          (if hit then Matched else Recovery) version (if hit then Just 0 else Nothing)
        unless hit (report RawProjection ReuseWork Recovery version Nothing)
        atomicModifyIORef' workRef (\(projected,hits) ->
          (if hit then (projected,hits + 1) else (projected + 1,hits),()))
      -- Cache counters count owners. A partial hit is work for the owner,
      -- with finer-grained counts and task timings at the unit boundary.
      observeBody owner version observation = do
        let hit = observation == PreparedBodyReused
        modifyIORef' reuseRef (Map.insertWith (&&) owner hit)
        report PreparedBody (case observation of
            PreparedBodyReused -> ReuseHit
            PreparedBodyDisabled -> ReuseDisabled
            PreparedBodyMiss -> ReuseMiss)
          (case observation of
            PreparedBodyReused -> Matched
            PreparedBodyDisabled -> CacheDisabled
            PreparedBodyMiss -> Recovery) version (if hit then Just 0 else Nothing)
      prepare :: Module -> Maybe ReuseModule -> TaskComponent -> PreparedBodyReuse
        -> IO result -> TaskAttempt -> IO result
      prepare owner version component observation task attempt = do
        result <- timeTaskDetailPhase timing "prepared_graph" "prepared_stg_task_service"
          reuse (Just attempt) (TaskOwner owner (versionStamp version) Nothing component) task
        unless (observation == PreparedBodyReused) $
          report PreparedBody ReuseWork
            (if observation == PreparedBodyDisabled then CacheDisabled else Recovery) version Nothing
        pure result
      wholeJob owner version selected observation task attempt = do
        (body,remember) <- prepare owner version WholeModuleTask observation task attempt
        unless (pmModule body == owner) (throwIO WorldCellCorrupt)
        row <- lower selected body
        pure (ProjectedOriginal row remember)
      unitJob owner version selected part observation task attempt = do
        let component = case part of
              OriginalComponent anchor -> OriginalComponentTask anchor
              ConstructorWorkers -> ConstructorWorkersTask
        body <- prepare owner version component observation (runPreparedModuleTask task) attempt
        unless (pmModule body == owner && pmHomeUnit body == Just part) (throwIO WorldCellCorrupt)
        selection <- beginSupportSelection basis completedRaw env selected context body >>= maybe
          (throwIO (NativeInventoryBackingFailure "HOME support requires its original roster and matching interface")) pure
        pure (PreparedSupport part body selection)
      run jobs = do
        _ <- runCompilerWorklistWithAttempt executor (\attempt job -> job attempt)
          (const (pure ())) (const incorporate) jobs
        pure ()
      start roots initial = do
        -- Even a declaration with no runtime exports needs its checking
        -- module until a source can be issued with empty native coverage.
        support <- maybe (pure []) (ensure (symbolOwner (projectionEntry context))) roots
        let source prepared _ = do
              row <- lower interfaces prepared
              pure (ProjectedOriginal row (pure ()))
        run (map source initial ++ support)
      symbolOwner identity = mkModule (stringToUnit (T.unpack (symbolUnit identity)))
        (mkModuleName (T.unpack (symbolModule identity)))
      addSiblings body = modifyIORef' siblingsRef (\known -> Map.union known (pmSitedSiblings body))
      completed row = do
        let raw = indexedOriginalRaw row
            body = indexedOriginalModule row
        modifyIORef' modulesRef (Map.insert (pmModule body) row)
        addSiblings body
        ensure (rawOriginalProductOwner raw) (rawOriginalProductDemands raw)
      incorporate (ProjectedOriginal row remember) = remember >> completed row
      incorporate (PreparedSupport part body selection) = do
        let owner = pmModule body
        state <- Map.lookup owner <$> readIORef supportRef
        case state of
          Just (Selecting support version tops pending)
            | Just (PendingUnit wanted) <- Map.lookup part pending -> do
              -- Private and floated names have no Core lookup entry. Route
              -- them from this component before following its outgoing edges.
              let names = Map.fromSet (const part) (supportSymbols selection)
              unless (Map.disjoint names tops) $
                throwIO (NativeInventoryBackingFailure "overlapping HOME component binder")
              when (Map.null tops) (addSiblings body)
              let (next,imports) = extendSupportSelection wanted selection
                  units' = Map.insert part (ProjectingUnit next) pending
              modifyIORef' supportRef (Map.insert owner (Selecting support version (Map.union names tops) units'))
              ensure owner imports
          _ -> throwIO WorldCellCorrupt
      -- Binding demand, rather than an owner hit, drives reachability.
      -- Register each unit before returning its task to the executor.
      visit owner support version tops pending wanted = do
        let route (current,jobs,edges) symbol = do
              let arrival = Set.singleton symbol
                  store part progress = Map.insert part progress current
                  revisit part (PendingUnit symbols) =
                    pure (store part (PendingUnit (Set.insert symbol symbols)),jobs,edges)
                  revisit part (ProjectingUnit selection) =
                    let (next,imports) = extendSupportSelection arrival selection
                    in pure (store part (ProjectingUnit next),jobs,Set.union edges imports)
              case Map.lookup symbol tops of
                Just part -> maybe (throwIO WorldCellCorrupt) (revisit part) (Map.lookup part current)
                Nothing -> case homeWorkFor support symbol of
                  -- Missing definitions remain unresolved. Only the actual
                  -- declaration can establish a component's coordinates.
                  Nothing -> pure (current,jobs,edges)
                  Just (HomeWork part size acquire) -> case Map.lookup part current of
                    Just progress -> revisit part progress
                    Nothing -> do
                      (observation,task) <- acquire
                      observeBody owner version observation
                      emitCount timing "original_home_selected_core_groups" (fromIntegral size)
                      when (observation == PreparedBodyReused) $
                        emitCount timing "original_home_reused_core_groups" (fromIntegral size)
                      selected <- readIORef selectedRef
                      let job = unitJob owner version selected part observation task
                      pure (store part (PendingUnit arrival),job:jobs,edges)
        (units',jobs,imports) <- foldM route (pending,[],Set.empty) (Set.toAscList wanted)
        modifyIORef' supportRef (Map.insert owner (Selecting support version tops units'))
        more <- if Set.null imports then pure [] else ensure owner imports
        pure (reverse jobs ++ more)
      ensure producer requested = do
        let reached = Set.difference requested external
        -- A known roster cannot resolve competing historical generations
        -- for a newly reached binder.
        forM_ sourceInputs $ \inputs -> withPreparedWorldStageInputs inputs $ \_ facts _ ->
          forM_ (worldCellDependencyBasis facts) $ \dependencyBasis ->
            requireUnambiguousDependencySymbols dependencyBasis reached
        let byOwner = Map.fromListWith Set.union
              [(owner,Set.singleton identity) | identity <- Set.toList reached
                , let owner = symbolOwner identity
                , toUnitId (moduleUnit owner) `Set.member` hsc_all_home_unit_ids env
                , owner `Set.notMember` sourceOwners]
        fmap concat $ forM (Map.toAscList byOwner) $ \(owner,wanted) ->
          if withheld owner wanted then pure [] else do
            current <- Map.lookup owner <$> readIORef supportRef
            case current of
              Just NoSupport -> pure []
              Just WholeSupport -> pure []
              Just (Selecting support version tops pending) ->
                visit owner support version tops pending wanted
              Nothing -> do
                result <- acquireOriginal owner producer wanted
                case result of
                  Nothing -> do
                    modifyIORef' supportRef (Map.insert owner NoSupport)
                    report OriginalRecovery ReuseMiss Absent (ownerVersion interfaces owner) (Just 0)
                    pure []
                  Just (AcquiredSupport admission plan) -> do
                    forM_ admission $ \original -> do
                      modifyIORef' admittedRef (Map.insert owner original)
                      modifyIORef' selectedRef (extendInterfaces owner original)
                    selected <- readIORef selectedRef
                    let version = ownerVersion selected owner
                    when (isJust admission) (report OriginalRecovery ReuseWork Recovery version Nothing)
                    case plan of
                      WholeBody observation task -> do
                        modifyIORef' supportRef (Map.insert owner WholeSupport)
                        when (isJust admission && observation /= PreparedBodyMiss) $
                          report OriginalRecovery ReuseHit Matched version Nothing
                        observeBody owner version observation
                        pure [wholeJob owner version selected observation task]
                      SelectedBody support -> do
                        unless (homePlanOwner (supportPlan support) == owner) (throwIO WorldCellCorrupt)
                        emitCount timing "original_home_available_core_groups"
                          (fromIntegral (homePlanGroupCount (supportPlan support)))
                        visit owner support version Map.empty Map.empty wanted
      observe prepared = lower interfaces prepared >> pure ()
      complete prepared = do
        captured <- lookupCachedOriginalWithTops basis completedRaw env interfaces context prepared
        raw <- maybe (fail "native completion has no worker-published original projection") pure captured
        completed raw >>= run
      finish = do
        completeRows <- readIORef modulesRef
        usage <- readIORef reuseRef
        admissions <- readIORef admittedRef
        owners <- readIORef supportRef
        supportRows <- fmap concat $ forM (Map.toAscList owners) $ \(owner,state) -> case state of
          NoSupport -> pure []
          WholeSupport | Map.member owner completeRows -> pure []
                       | otherwise -> throwIO WorldCellCorrupt
          Selecting _ version _ pending -> do
            results <- forM (Map.elems pending) $ \unit -> case unit of
              PendingUnit{} -> throwIO WorldCellCorrupt
              ProjectingUnit selection -> do
                result@(hit,row) <- finishSupportSelection selection
                observeRow hit row
                pure result
            unless (null results) (record version (all fst results))
            when (Map.lookup owner usage == Just True && Map.member owner admissions) $ do
              report OriginalRecovery ReuseHit Matched version Nothing
              when (isJust (lookupCanonical owner)) $
                emitCount timing "world.cell.canonical_body_cache_hits" 1
            pure (map snd results)
        let rows = Map.elems completeRows ++ supportRows
            (homeIndex,assembled) = assembleOriginalHomeIndex rows
            modules = indexedHomeModules homeIndex
        raw <- either (throwIO . OriginalAssemblyFailure) pure (assembleOriginalProducts rows)
        emitCount timing "original_indexed_module_rosters" (fromIntegral assembled)
        unless (sourceOwners `Set.isSubsetOf` Set.fromList (map pmModule modules))
          (fail "original product settlement still has queued source owners")
        let (products,_) = settleOriginalHomeModuleProducts env external raw
        (projected,hits) <- readIORef workRef
        emitCount timing "original_raw_projected_modules" projected
        emitCount timing "original_raw_cache_hits" hits
        let reused = Map.size (Map.filter id usage)
        emitCount timing "original_prepared_cache_hits" (fromIntegral reused)
        emitCount timing "original_prepared_new_modules" (fromIntegral (Map.size usage - reused))
        emitCount timing "original_advertised_native_binders" (fromIntegral (Set.size external))
        reported <- atomicModifyIORef' reportedRef (\previous -> (True,previous))
        unless reported $ forM_ reuse $ \identity ->
          forM_ [OriginalRecovery,PreparedBody,RawProjection] (emitReuseComplete timing identity)
        pure (modules,PreparedProductContext products basis admissions homeIndex Nothing (Just raw) (Just completedRaw) external Nothing Nothing emptyPreparedPackageOutputs)
      samePhysical left right = do
        first <- evaluate left >>= makeStableName
        second <- evaluate right >>= makeStableName
        pure (first == second)
      matches selectedEnv selectedExact selectedInterfaces selectedContext selectedExternal initial = do
        recorded <- readIORef modulesRef
        admitted <- readIORef admittedRef
        let owners = Set.fromList (map pmModule initial)
            selectedVersion = maybe (const Nothing) originalVersionLookup selectedExact
            sameVersion owner = case (canonicalVersion owner,selectedVersion owner) of
              (Just previous,Just current) -> previous == current
              _ -> False
            selected = Map.union selectedInterfaces (Map.fromList
              [(moduleName owner,hm_iface (finalizedHomeModInfo (admittedOriginalModule original)))
                | (owner,original) <- Map.toAscList admitted])
        if selectedExternal /= external || owners /= sourceOwners
            || not (all sameVersion (Map.keys admitted)) then pure False else do
          sameSource <- fmap and $ forM initial $ \prepared ->
            maybe (pure False) (samePhysical prepared . indexedOriginalModule) (Map.lookup (pmModule prepared) recorded)
          sameRaw <- fmap and $ forM (Map.elems recorded) $ \row -> do
            selectedRaw <- lookupCachedOriginalHomeModuleProducts basis completedRaw selectedEnv
              selected selectedContext (indexedOriginalModule row)
            maybe (pure False) (samePhysical (indexedOriginalRaw row)) selectedRaw
          pure (sameSource && sameRaw)
      fallback = prepareOriginalProductsUsingCollectorWithReuse Nothing basis
        (Just completedRaw) (Just cache) executor reuse sourceInputs acquired
  pure (OriginalProductWorklist start observe complete finish matches fallback)
  where
    admitPriorNative selected inputs = withPreparedWorldStageInputs inputs $ \prepared _ prior ->
      case prior of
        Nothing -> pure selected
        Just staged@(StagedOriginalProducts certified _ _ _ _) -> do
          names <- stagedOriginalBindings prepared staged
          case certifiedTargetContext certified of
            Nothing | Map.null names -> pure selected
            Nothing -> throwIO (PriorNativeBindingWithoutCertificate (snd (Map.findMin names)))
            Just certification -> do
              validateStagedNativeInputs staged selected
              let store = certifiedStageNativeStore certification
                  backed identity = Map.member identity (NativeInventory.certifiedNativeReferences store)
                    || case Map.lookup identity (NativeInventory.certifiedNativeBinderOwners store) of
                      Nothing -> False
                      Just coordinate -> maybe False (elem identity . certifiedGroupBinders . NativeInventory.certifiedNativeGroupEvidence)
                        (Map.lookup coordinate (NativeInventory.certifiedNativeGroups store))
              forM_ (Map.elems names) $ \identity -> unless (backed identity)
                (throwIO (PriorNativeBindingWithoutCertificate identity))
              _ <- mergeOriginalBindings (basisOriginalBindings selected) names
              let modules = Map.fromList
                    [(mkModule (stringToUnit (T.unpack unit)) (mkModuleName (T.unpack name)),
                        NativeInventory.PriorNativeModule store)
                    | (unit,name) <- Set.toAscList (NativeInventory.certifiedNativeModuleOwners store)]
              pure selected {NativeInventory.inputBasisBindings = Map.union
                (Map.map (\identity -> (identity,NativeInventory.PriorNativeInput store)) names)
                (NativeInventory.inputBasisBindings selected)
                , NativeInventory.inputBasisImportedModules = Map.union
                    (NativeInventory.inputBasisImportedModules selected) modules}
    stageCanonicalInputs (WorldStageInputs _ prior _ _ current _ _) =
      completedCanonicalInputs prior ++ [current]
    completedCanonicalInputs previous = collect previous []
      where
        collect Nothing inputs = inputs
        collect (Just (CompletedWorldProducts _
            (StagedOriginalProducts _ _ _ _ (StageInputAdditions _ current _)) earlier _)) inputs =
          collect earlier (current : inputs)
    admitCanonical selected additions = do
      let previous = NativeInventory.inputBasisCanonicalSources selected
      validateCanonicalOriginalInputs (`Map.lookup` previous) additions
      pure selected {NativeInventory.inputBasisCanonicalSources = Map.union
        (Map.fromList (maybe [] canonicalOriginalInputEntries additions)) previous}

-- Captures come from the exact scope, including its admitted checked values,
-- or the candidate owner. Their original bytes supply type dependency seals;
-- this lookup does not turn checked values into source finalizations or native
-- execution recipes.
retainedOriginalInterfaces :: PreparedPipelineResult -> [ExactIfaceArtifact]
retainedOriginalInterfaces prepared =
  [artifact | scope <- maybe [] pure (compilationScope <$> preparedExactCompilation prepared)
    , (artifact, _, _) <- scopeInterfaces scope]
  ++ [artifact | scope <- maybe [] pure (compilationScope <$> preparedExactCompilation prepared)
    , artifact <- scopeValueInterfaces scope]
  ++ [ExactIfaceArtifact (candidateUnit candidate) (candidateModule candidate)
        (candidateInterface candidate) (candidateInterfaceSha256 candidate)
        (candidateInterfaceRequirements candidate)
     | candidate <- pprAcceptedCandidates prepared]

-- | Share the selected interfaces with finalization and type-witness sealing.
newPreparedOriginalInterfaceArtifacts :: PreparedPipelineResult -> FilePath -> IO OriginalInterfaceArtifacts
newPreparedOriginalInterfaceArtifacts prepared = newPreparedOriginalInterfaceArtifactsWithPrior prepared Nothing Nothing

newPreparedOriginalInterfaceArtifactsWithPrior
  :: PreparedPipelineResult -> Maybe WorldCellInputs -> Maybe StagedOriginalProducts
  -> FilePath -> IO OriginalInterfaceArtifacts
newPreparedOriginalInterfaceArtifactsWithPrior prepared worldInputs prior directory = do
  let worldInterfaces = maybe [] worldCellTypeInterfaces worldInputs
      previous = maybe Map.empty stagedTypeInterfaces prior
      current = Map.fromList [((exactUnit artifact,exactModule artifact),(artifact,body)) | (artifact,body) <- worldInterfaces]
  unless (all (\(artifact,body) -> Map.lookup (exactUnit artifact,exactModule artifact) current == Just (artifact,body)) worldInterfaces)
    (fail "current type interface captures conflict")
  retained <- either fail pure (retainTypeInterfaceCaptures previous current)
  let readRetained artifact = case retainedTypeInterfaceBody retained artifact of
        Just body -> pure body
        _ -> readOrdinary artifact
  newOriginalInterfaceArtifactsWithReader readRetained (prHscEnv result)
    (pprFinalizedModules prepared) (retainedOriginalInterfaces prepared ++ map fst (Map.elems retained))
    (prInjectedSessionInterfaces result) (prProducedSessionInterfaces result) directory
  where
    result = pprPipelineResult prepared
    readOrdinary artifact = case compilationScope <$> preparedExactCompilation prepared of
      Just scope | artifact `elem` ([iface | (iface,_,_) <- scopeInterfaces scope] ++ scopeValueInterfaces scope) ->
        scopeInterfaceToken scope artifact
      _ -> case [preparedCandidateProof admission | admission <- pprCandidateAdmissions prepared
          , let candidate = preparedCandidateOriginal admission
          , (candidateUnit candidate,candidateModule candidate,candidateInterface candidate)
              == (exactUnit artifact,exactModule artifact,exactPath artifact)] of
        [proof] -> canonicalProofInterfaceBody proof artifact
        _ -> fail "retained interface lacks its prepared admission owner"

newPreparedWorldInterfaceArtifacts :: WorldStageInputs -> FilePath -> IO OriginalInterfaceArtifacts
newPreparedWorldInterfaceArtifacts inputs directory = withPreparedWorldStageInputs inputs $ \prepared world _ -> do
  let result = pprPipelineResult prepared
      captures = worldCellTypeInterfaces world
      selected = Map.fromList [((exactUnit artifact,exactModule artifact),(artifact,body)) | (artifact,body) <- captures]
      readInput artifact = case Map.lookup (exactUnit artifact,exactModule artifact) selected of
        Just (issued,body) | sameExactInterfaceIdentity issued artifact -> pure body
        _ -> case lookupStageType inputs (mkModule (stringToUnit (exactUnit artifact)) (mkModuleName (exactModule artifact))) of
          Just (issued,body) | sameExactInterfaceIdentity issued artifact -> pure body
          _ -> fail "World TYPE input has no bound capture"
  newOriginalInterfaceArtifactsWithLookup readInput (lookupStageType inputs) (prHscEnv result)
    (pprFinalizedModules prepared) (map fst captures)
    (prInjectedSessionInterfaces result) (prProducedSessionInterfaces result) directory

writeCertifiedProductsKeeping
  :: [FilePath] -> OriginalInterfaceArtifacts -> FilePath -> PreparedPipelineResult -> Maybe PreparedModuleProducts
  -> [(String, WireProgram)] -> IO CertifiedOriginalProducts
writeCertifiedProductsKeeping includes originalInterfaces outDir prepared productContext targets =
  writeCertifiedProductsKeepingWithOriginals includes originalInterfaces outDir prepared
    (fmap (\products -> PreparedProductContext products (pprNativeInputBasis prepared) Map.empty (prepareHomeIndex (pprModules prepared)) Nothing Nothing Nothing Set.empty Nothing Nothing emptyPreparedPackageOutputs) productContext) targets

writeCertifiedProductsKeepingWithOriginals
  :: [FilePath] -> OriginalInterfaceArtifacts -> FilePath -> PreparedPipelineResult -> Maybe PreparedProductContext
  -> [(String, WireProgram)] -> IO CertifiedOriginalProducts
writeCertifiedProductsKeepingWithOriginals includes originals directory prepared context targets = do
  (certified,_,_,(),_) <- writeCertifiedProducts ArchiveInventory includes originals directory prepared context targets
  pure certified

writeCertifiedSegmentProducts
  :: [(BS.ByteString,Word64)] -> FileOffer -> [FilePath] -> OriginalInterfaceArtifacts -> FilePath -> PreparedPipelineResult
  -> PreparedProductContext -> IO StagedOriginalProducts
writeCertifiedSegmentProducts offered files includes originals directory prepared context =
  fst <$> writeSegmentOutputs offered files includes originals directory prepared context

-- A live selection is consumed by the pending receipt. Completed stages keep
-- only its seal alongside the other logical outputs.
writeSegmentOutputs
  :: [(BS.ByteString,Word64)] -> FileOffer -> [FilePath] -> OriginalInterfaceArtifacts -> FilePath -> PreparedPipelineResult
  -> PreparedProductContext -> IO (StagedOriginalProducts,Maybe WorldSourceReceipt)
writeSegmentOutputs offered files includes originals directory prepared rawContext = do
  context <- admitCurrentOriginalProducts originals directory prepared rawContext
  inventory <- maybe (fail "World stage lacks its admitted current original inventory") pure
    (preparedCurrentOriginalInventory context)
  (certified,bytes,outputs,(packSeal,pack),selection) <- writeCertifiedProducts (WorldRowInventory (Set.fromList offered) files)
    includes originals directory prepared (Just context) []
  let current = finalizedTypeInterfaces (certifiedFinalizedArtifacts certified)
      prior = case preparedStageInputs context of Just (WorldStageInputs _ previous _ _ _ _ _) -> previous; Nothing -> Nothing
      candidates = Map.union current (originalRetainedInterfaceCaptures originals)
  additions <- foldM (\known (key,pair) -> case lookupCompletedType prior (pairOwner pair) of
      Nothing -> pure (Map.insert key pair known)
      Just old -> either fail (const (pure known))
        (retainTypeInterfaceCaptures (Map.singleton key old) (Map.singleton key pair))) Map.empty (Map.toAscList candidates)
  let canonical = canonicalOriginalInputAdditions (lookupCompletedCanonical prior) (pprCanonicalOriginalInputs prepared)
      staged = StagedOriginalProducts certified (directory </> "certified-products.cbor") bytes (StagedOutputFiles outputs packSeal pack)
        (StageInputAdditions additions canonical (currentOriginalGroupMetadata inventory))
  pure (staged,selection)

writeCertifiedSegmentItemProductsWithInputs
  :: PreparedPipelineResult -> StagedOriginalProducts -> FilePath -> PreparedPackageTarget
  -> IO (FilePath,Set.Set (SymbolIdentity,Word64))
writeCertifiedSegmentItemProductsWithInputs prepared (StagedOriginalProducts originals _ _ _ _) directory target = do
  context <- maybe (fail "item output lacks its segment original certification") pure
    (certifiedTargetContext originals)
  (bytes,inputs) <- encodeCertifiedItemProductsWithInputs
    (prHscEnv (pprPipelineResult prepared)) context target >>= either fail pure
  let name = "certified-products.cbor"
  BS.writeFile (directory </> name) bytes
  pure (name,inputs)

-- A published original retains the values needed by its public runtime
-- exports and every instance dictionary in its actual interface inventory.
-- This reads the completed compiler owner; it neither recertifies declarations
-- nor treats the checking wrapper's unit root as the publication root.
data DeclarationPublicationRoots = DeclarationPublicationRoots
  !(StableName PreparedPipelineResult) !(String,String) !String !(Set.Set SymbolIdentity)

declarationPublicationBinders :: DeclarationPublicationRoots -> Set.Set SymbolIdentity
declarationPublicationBinders (DeclarationPublicationRoots _ _ _ roots) = roots

declarationPublicationHome :: PreparedPipelineResult -> PlannedDeclarationInventory
  -> Either String HomeModInfo
declarationPublicationHome prepared inventory =
  case lookupHpt (hsc_HPT environment) (mkModuleName (snd owner)) of
    Nothing -> Left "published declaration lost its completed compiler interface"
    Just home
      | let iface = hm_iface home
      , (unitString (moduleUnit (mi_module iface)),moduleNameString (moduleName (mi_module iface))) == owner
      , show (mi_iface_hash (mi_final_exts iface)) == plannedInterfaceFingerprint inventory -> Right home
      | otherwise -> Left "published declaration differs from its completed compiler interface"
  where
    environment = prHscEnv (pprPipelineResult prepared)
    owner = plannedOriginalOwner inventory

issueDeclarationPublicationRoots
  :: PreparedPipelineResult -> PlannedDeclarationInventory
  -> IO (Either String DeclarationPublicationRoots)
issueDeclarationPublicationRoots prepared inventory = case declarationPublicationHome prepared inventory of
  Left reason -> pure (Left reason)
  Right home -> do
    identity <- makeStableName prepared
    runtime <- authoredDeclarationBinders (prHscEnv (pprPipelineResult prepared)) (hm_iface home)
    pure (DeclarationPublicationRoots identity (plannedOriginalOwner inventory)
      (plannedInterfaceFingerprint inventory) . Set.fromList . map preparedRootIdentity <$> runtime)

-- The selected roots were issued from this completed HPT before native
-- certification. Publication rechecks that owner and consumes the same roots.
stagedDeclarationInputReferences
  :: PreparedPipelineResult -> StagedOriginalProducts -> PlannedDeclarationInventory
  -> DeclarationPublicationRoots -> IO (Either String (Set.Set (SymbolIdentity,Word64)))
stagedDeclarationInputReferences prepared (StagedOriginalProducts originals _ _ _ _) inventory issued = do
  actual <- makeStableName prepared
  pure $ do
    _ <- declarationPublicationHome prepared inventory
    let DeclarationPublicationRoots identity owner fingerprint roots = issued
    unless (identity == actual && owner == plannedOriginalOwner inventory
        && fingerprint == plannedInterfaceFingerprint inventory)
      (Left "published declaration roots differ from their completed compiler interface")
    context <- maybe (Left "published declaration lacks its native certification context") Right
      (certifiedTargetContext originals)
    certifiedBinderInputClosure context roots

-- The generated target has an independent issuer. Every other source and
-- lookup belongs to the same ordered capture that issued this stage.
validateWorldDependencies :: WorldCellInputs -> DependencyEvidence -> IO WorldSources.VerifiedStageSources
validateWorldDependencies world evidence = do
  let sources = worldCellSources world
      (target,sha) = worldCellSourceSnapshot world
      storage = maybe WorldSources.FileStage WorldSources.ResidentStage (worldCellResidentSource world)
  checked <- WorldSources.verifyStageSources sources storage (DependencySource target (digestHex sha))
    (dependencySources evidence) >>= maybe (throwIO WorldCellUnavailable) pure
  either (const (throwIO WorldCellUnavailable)) pure
    (WorldSources.verifyResolutions sources (dependencyResolutions evidence))
  pure checked

publishStagedOriginalProducts :: PreparedPipelineResult -> StagedOriginalProducts -> IO CertifiedOriginalProducts
publishStagedOriginalProducts prepared (StagedOriginalProducts certified path bytes files _) = do
  outputs <- either fail pure (appendFreshOutputSeals (stagedSemanticSeals files) (stagedPackSeals files))
  revalidatePreparedCandidateInputs prepared
  let env = prHscEnv (pprPipelineResult prepared)
  case preparedExactCompilation prepared of
    Nothing -> do
      revalidateExactScopesAtWithOutputs RetainedProductsPublication env [] outputs >>= either fail pure
      BS.writeFile path bytes
    Just compilation -> writeCheckedExactCompilationWithOutputsAndPublication env compilation
      (certifiedFreshDependencies certified) outputs (PublishCertificate path bytes)
  pure certified

data ProductInventory output where
  ArchiveInventory :: ProductInventory ()
  WorldRowInventory :: Set.Set (BS.ByteString,Word64) -> FileOffer -> ProductInventory (FreshOutputSeals,(FilePath,BS.ByteString))

writeCertifiedProducts
  :: ProductInventory output
  -> [FilePath] -> OriginalInterfaceArtifacts -> FilePath -> PreparedPipelineResult -> Maybe PreparedProductContext
  -> [(String, WireProgram)] -> IO (CertifiedOriginalProducts, BS.ByteString, FreshOutputSeals, output, Maybe WorldSourceReceipt)
writeCertifiedProducts delivery includes originalInterfaces outDir prepared productContext targets = do
    let hscEnv = prHscEnv (pprPipelineResult prepared)
        kind :: CertifiedProductKind
        kind = case delivery of
          ArchiveInventory -> OrdinaryProductFacts
          WorldRowInventory _ _ -> SegmentOriginalFacts
        fileOffer :: FileOffer
        fileOffer = case delivery of
          ArchiveInventory -> mempty
          WorldRowInventory _ files -> files
    timing <- readTimingEnabled
    issued <- traverse (admitCurrentOriginalProducts originalInterfaces outDir prepared) productContext
    let PreparedPackageOutputs packageInterfaces packageLinks validationTargets =
          maybe emptyPreparedPackageOutputs preparedPackageOutputs issued
        packageWrites = packageProducts (packageLinkIndexRelation packageLinks)
        capturedPackages = Map.map (\(path,body) -> (outDir </> path,body)) packageInterfaces
    let dependencies = preparedFreshDependencies prepared
    capturedFinalization <- case issued >>= preparedCurrentOriginalInventory of
      Just inventory -> pure (currentOriginalFinalized inventory)
      Nothing -> timeDetailPhase timing "module_products" "capture_finalization" $
        capturePreparedFinalization Nothing Nothing originalInterfaces outDir prepared
          (freshSourceOwners dependencies)
    (finalized,finalizedOutputs) <- materializeFinalizedModuleArtifactsWithOutputs fileOffer outDir capturedFinalization
    let retained = maybe Map.empty preparedRetainedOriginals issued
        retainedProofs = Map.fromList
          [((unitString (moduleUnit owner),moduleNameString (moduleName owner)),admittedOriginalProof original)
          | (owner,original) <- Map.toAscList retained]
        -- A demanded prior source has its actual finalized interface here;
        -- its source-less Finder location cannot reissue that compiler fact.
        selectedInterfaces = Map.union (Map.fromList
          [(moduleName owner,hm_iface (finalizedHomeModInfo (admittedOriginalModule original)))
          | (owner,original) <- Map.toAscList retained]) (pprProductInterfaces prepared)
        inventory = issued >>= preparedCurrentOriginalInventory
        availability = maybe Map.empty currentOriginalAvailability inventory
        freshEncodings = maybe [] currentOriginalProducts inventory
        freshProducts = map originalProductEncoding freshEncodings
        productPackages = Map.fromList
          [((T.unpack unit,T.unpack name), artifactBytes (originalPackageSidecar product))
          | product <- freshEncodings, let (unit,name,_,_) = moduleProductInput (originalProductEncoding product)]
    (productOutput,packageInventoryOutput,transport) <- timeDetailPhase timing "module_products" "write_products" $
      writeProductInventory delivery outDir freshEncodings
        [(unit,name,bytes) | ((unit,name),bytes) <- Map.toAscList productPackages]
    let withCertified = foldr (\candidate -> Map.insert
          (candidateUnit candidate, candidateModule candidate) ProductReady)
          availability (pprAcceptedCandidates prepared)
        withAvailability node = node
          { dependencyModuleProduct = if dependencyModuleBoot node
              then ProductBoot
              else Map.findWithDefault (dependencyModuleProduct node)
                (dependencyModuleUnit node, dependencyModuleName node) withCertified
          }
        freshDependencies = dependencies
          { dependencyModules = map withAvailability (dependencyModules dependencies) }
        finalDependencies = case preparedSourceRoute prepared of
          PreparedOrdinarySource -> freshDependencies
          _ -> freshDependencies
            { dependencyCacheSafe = False, dependencySelectionComplete = False }
        rowOwner = originalProjectionRowOwner =<< (preparedRowCache =<< issued)
    (dependencyOutput@(_,evidenceBytes),dependencyBases,selection) <- timeDetailPhase timing "module_products" "dependency_evidence" $
      case (kind,preparedSourceRoute prepared) of
        (SegmentOriginalFacts,PreparedWorldSource _ domain) -> do
          inputs <- maybe (fail "World dependencies lack their issuing stage") pure (issued >>= preparedStageInputs)
          withPreparedWorldStageInputs inputs $ \_ world _ -> do
            let sources = worldCellSources world
                roots = WorldSources.sourceRoots sources
                reuse key fresh = do
                  result@(hit,_) <- reuseWorldDependencyEncoding rowOwner key fresh
                  emitCount timing "world_dependency_base_reused" (if hit then 1 else 0)
                  pure result
            unless (domain == WorldSources.sourceDomain sources) (throwIO WorldCellCorrupt)
            checked <- validateWorldDependencies world finalDependencies
            (descriptor,body) <- writeWorldDependencyEvidence reuse fileOffer outDir domain
              roots (worldCellSourceSnapshot world) finalDependencies
            (receipt,selected) <- writeWorldSourceSelection rowOwner fileOffer outDir domain
              roots (worldCellSourceSelection world)
            pure ((outDir </> "dependencies.cbor",descriptor),body : maybeToList selected,Just (WorldSourceReceipt checked receipt))
        _ -> do
          json <- writeDependencyEvidence outDir finalDependencies
          pure ((outDir </> "dependencies.json",json),[],Nothing)
    sourceRecipe <- case preparedSourceRoute prepared of
      PreparedOrdinarySource -> pure OrdinaryExecutionSource
      PreparedWorldSource base domain -> pure
        (WorldExecutionSourceUnavailable base domain UnsupportedSourceRecipe)
      PreparedExactSource compilation -> issueFreshExecutionSource includes prepared freshDependencies
        [product | product <- freshProducts, let (unit,name,_,_) = moduleProductInput product
          , Map.notMember (T.unpack unit,T.unpack name) retainedProofs]
        productPackages (compilationScope compilation)
    executionOutput <- case sourceRecipe of
      ExactExecutionSourceAvailable graph -> do
        let bytes = executionGraphBytes graph
        BS.writeFile (outDir </> "execution-source.cbor") bytes
        pure [(outDir </> "execution-source.cbor",bytes)]
      _ -> pure []
    (targetContext,certificateBytes,certifiedFiles) <- timeDetailPhase timing "module_products" "certify" $ do
      -- The strict map forces only the tuple. Leave the stage version lazy
      -- until certification chooses between it and the closed support version.
      let stageVersion module_ seals = case NativeInventory.emittedVersionBasis seals of
            Nothing -> ""
            Just (NativeInventory.EmittedVersionBasis producer semantic source) ->
              let body = NativeInventory.emittedModuleEncoding module_
                  (unit,name,iface,_) = moduleProductInput body
              in T.pack (productVersionFromDigests producer semantic
                (T.unpack unit) (T.unpack name) (T.unpack (Execution.sha256HexText source))
                iface (moduleProductBytes body) (NativeInventory.emittedModulePackageBytes module_))
          emittedSeals = Map.fromList
            [( (Execution.ownerUnit owner,Execution.ownerModule owner)
             , (stageVersion module_ seals
               ,Execution.sha256HexText (NativeInventory.emittedInterfaceSeal seals)
               ,Execution.sha256HexText (NativeInventory.emittedNativeSeal seals)
               ,Execution.sha256HexText (NativeInventory.emittedPackageSeal seals)))
            | module_ <- maybe [] (NativeInventory.inventoryEmittedModules . currentNativeInventory) inventory
            , let owner = NativeInventory.emittedModuleOwner module_
                  seals = NativeInventory.emittedModuleSeals module_]
      reconciled <- case inventory of
        Just current -> pure (currentReconciledOriginalProducts current)
        Nothing -> either (ioError . userError) pure (reconcileOriginalProducts
          (compilationScope <$> preparedExactCompilation prepared) [])
      let previousContext = preparedPriorOriginalProducts =<< productContext
          priorContext = case previousContext of
            Nothing -> Nothing
            Just (StagedOriginalProducts previous _ _ _ _) -> certifiedTargetContext previous
      identity <- traverse worldStageProductIdentity (preparedStageInputs =<< issued)
      let target = tcg_mod (prTargetTcGblEnv (pprPipelineResult prepared))
          targetKey = case issued >>= preparedPrivateDriver of
            Just _ -> Nothing
            Nothing -> Just (T.pack (unitString (moduleUnit target)),T.pack (moduleNameString (moduleName target)))
          issuer = fmap (\world -> (rowOwner,targetKey,fst (worldProductIdentityDigests world),supportVersions)) identity
          supportVersions producer seal members =
            let bodies = Map.fromList [((u,n),(iface,encoding,originalPackageSidecar product))
                  | product <- freshEncodings, let encoding = originalProductEncoding product
                  , let (u,n,iface,_) = moduleProductInput encoding]
                context = SHA256.hash (BS.concat ("Tidepool World support v1\0" : seal :
                  concat [[moduleProductDigest body,artifactDigestBytes packages]
                    | (owner,_) <- members, let (_,body,packages) = bodies Map.! owner]))
            in Map.fromList [(key,T.pack (productVersionFromDigests producer context
                  (T.unpack u) (T.unpack n) (T.unpack source) iface (moduleProductBytes body) (artifactBytes packages)))
                | (key@(u,n),source) <- members, let (iface,body,packages) = bodies Map.! key]
      certified <- encodeCertifiedOriginalProductsWithPrior (pprPackageSource prepared) issuer fileOffer outDir priorContext (Just originalInterfaces)
        capturedPackages packageLinks (pprOriginalReferences prepared) kind
        (Map.fromList [((unit,name,ordinal),sites)
          | ((unit,name,_,ordinal),(_,sites)) <- Map.toAscList
              (maybe Map.empty currentOriginalMetadata inventory)])
        retainedProofs emittedSeals reconciled hscEnv sourceRecipe selectedInterfaces finalized
        (pprCandidateAdmissions prepared)
        (compilationScope <$> preparedExactCompilation prepared)
        (currentNativeInventory <$> inventory) targets validationTargets
        finalDependencies (snd productOutput) evidenceBytes
      case certified of
        Right (bytes,_,context,writes) -> do
          pure (case kind of OrdinaryProductFacts -> Nothing; SegmentOriginalFacts -> Just context,bytes,writes)
        Left reason -> do
          compilerDiagnostic ("product certification unavailable: " ++ reason)
          fail ("native product certification failed: " ++ reason)
    let previousNames = case preparedPriorOriginalProducts =<< productContext of
          Just (StagedOriginalProducts previous _ _ _ _) ->
            let CertifiedNameBindings _ bindings _ = certifiedNameBindings previous in bindings
          Nothing -> Map.empty
        currentNames = maybe Map.empty (NativeInventory.inventoryCurrentNames . currentNativeInventory) inventory
        externalNames = maybe Map.empty currentOriginalExternalNames inventory
    knownNames <- mergeOriginalBindings previousNames externalNames >>= (`mergeOriginalBindings` currentNames)
    issuer <- captureNameCacheIdentity (hsc_NC hscEnv)
    let nativeNames = Map.filter (\identity -> identity `Set.member` maybe Set.empty certifiedContextBinders targetContext) knownNames
        nameBindings = CertifiedNameBindings issuer nativeNames
          (Map.intersection currentNames nativeNames)
    -- Retain only Name and small identity facts, never lazy projections from
    -- the preparation's Id/details owner. The GHC details knots stay untouched.
    _ <- evaluate (forceHomeNames nativeNames)
    let owner = tcg_mod (prTargetTcGblEnv (pprPipelineResult prepared))
    (sourceOriginals,certificateOutputs) <- capturePreparedSourceOriginals fileOffer originalInterfaces prepared
      (unitString (moduleUnit owner),moduleNameString (moduleName owner)) finalized finalDependencies
    let previousCaptures = case preparedPriorOriginalProducts =<< productContext of
          Just (StagedOriginalProducts previous _ _ _ _) -> certifiedSourceCaptures previous
          Nothing -> Map.empty
    sourceCaptures <- foldM (\known (key,proof) -> do
      capture <- maybe (fail "source original certificate lacks its captured compiler owner") pure
        (Map.lookup key (finalizedLocalAdmissions finalized))
      case Map.lookup key known of
        Nothing -> pure (Map.insert key (SourceOriginalCapture proof capture) known)
        Just (SourceOriginalCapture old _) -> do
          unless (sameCanonicalCertificate old proof)
            (fail "source original conflicts with its earlier captured identity")
          pure known) previousCaptures (Map.toAscList sourceOriginals)
    let delivery = maybe IndividualProducts targetPackageDelivery targetContext
    packageOutputs <- case delivery of
      HeldPackageRelation -> pure []
      IndividualProducts -> forM packageWrites $ \(relative,body) -> do
        let path = outDir </> relative
        output <- deliverArtifact fileOffer body $ do
          createDirectoryIfMissing True (takeDirectory path)
          BS.writeFile path (artifactBytes body)
        pure (path,output)
    files <- either fail pure $ appendFreshOutputSeals certifiedFiles =<< freshOutputSealsFromWrites
      ([packageInventoryOutput,dependencyOutput] ++ executionOutput)
      ((fst productOutput,writtenArtifact (snd productOutput))
        : dependencyBases ++ finalizedOutputs ++ certificateOutputs ++ packageOutputs)
    outputSeals <- case delivery of
      HeldPackageRelation -> either fail pure (chargeHeldProducts (packageLinkIndexRelation packageLinks) files)
      IndividualProducts -> pure files
    case kind of
      SegmentOriginalFacts -> pure ()
      OrdinaryProductFacts -> do
        revalidatePreparedCandidateInputs prepared
        let publishCertificate = BS.writeFile (outDir </> "certified-products.cbor") certificateBytes
        case preparedExactCompilation prepared of
          Just compilation -> writeCheckedExactCompilationWithOutputsAndPublication hscEnv compilation
            freshDependencies outputSeals (PublishCertificate (outDir </> "certified-products.cbor") certificateBytes)
          Nothing -> do
            revalidateExactScopesAtWithOutputs RetainedProductsPublication hscEnv [] outputSeals >>= either fail pure
            publishCertificate
    pure (CertifiedOriginalProducts freshProducts sourceCaptures finalized sourceRecipe retainedProofs targetContext nameBindings freshDependencies,
      certificateBytes, outputSeals, transport, selection)


-- An immutable original product needs captured finalized Core as well as its
-- interface. Unsupported Core remains interface-only; native target projection
-- and required global ownership still enforce their own complete contracts.
admitModuleProducts :: OriginalInterfaceArtifacts -> PreparedProductContext
  -> Map.Map (String,String) LocalFinalizedAdmission
  -> Map.Map ModuleName ModIface
  -> Map.Map ModuleName PackageImportEvidence
  -> IO (Map.Map (String, String) ProductAvailability,
         [(ObservedOriginalProduct, SettledModuleGroups)], IO ())
admitModuleProducts originalInterfaces productContext finalized interfaces packageRoots = do
  let inventory = preparedProductInventory productContext
  timing <- readTimingEnabled
  forM_ (preparedModuleProductOmissions inventory) $ \(owner, omissions) ->
    forM_ omissions $ \omission ->
      compilerDiagnostic ("module product group omitted: " ++ unitString (moduleUnit owner) ++ ":" ++ moduleNameString (moduleName owner)
        ++ "#" ++ show (omittedOriginalOrdinal omission) ++ " "
        ++ show (omittedOriginalBinders omission) ++ " "
        ++ show (omittedOriginalReason omission))
  outcomes <- forM (settledModuleProductRows inventory) $ \(owner, outcome) -> do
    let name = moduleName owner
        key = (unitString (moduleUnit owner), moduleNameString name)
    let selectedInterface = Map.lookup owner retained >>= \original ->
          Just (hm_iface (finalizedHomeModInfo (admittedOriginalModule original)))
    case (selectedInterface <|> Map.lookup name interfaces) >>= \interface ->
        if mi_module interface == owner then Just interface else Nothing of
      Nothing -> do
        compilerDiagnostic ("module product unavailable: no interface for " ++ moduleNameString name)
        pure (key, ProductMissingInterface, Nothing)
      Just _ -> do
        canIssue <- if Map.member owner retained then pure True else case Map.lookup key finalized of
          Nothing -> throwIO (CandidateOriginalAuthorityMissing (fst key) (snd key))
          Just original -> pure (isJust (localFinalizedCore original))
        if not canIssue then do
          compilerDiagnostic ("module product unavailable: " ++ moduleNameString name
            ++ ": finalized Core cannot issue an immutable native original")
          pure (key, ProductInterfaceOnly, Nothing)
        else case outcome of
          Left reason -> do
            compilerDiagnostic ("module product unavailable: " ++ moduleNameString name
              ++ ": " ++ show reason)
            pure (key, ProductProjectionRejected, Nothing)
          -- A captured interface with no current groups carries metadata only.
          -- It cannot issue a native owner without a current executable group;
          -- prior native ownership remains in the staged certification context.
          Right Nothing -> pure (key, ProductInterfaceOnly, Nothing)
          Right (Just groups) -> issue timing key name owner groups
  let selected = [issued | (_,_,Just issued) <- outcomes]
      publish = do
        mapM_ (\(_,_,save) -> save) selected
        when timing $ do
          let reusedCount = toInteger (length [() | (_,True,_) <- selected])
          emitCount timing "original_module_rows_reused" reusedCount
          emitCount timing "original_module_rows_encoded" (toInteger (length selected) - reusedCount)
        when timing $ forM_ (preparedRowCache productContext) $ \cache -> do
          (owners,bytes,residual) <- originalProjectionRowRetention cache
          emitCount timing "original_module_row_memo_entries" (fromIntegral owners)
          emitCount timing "original_module_row_memo_charged_bytes" bytes
          emitCount timing "original_module_row_memo_residual_budget" residual
  pure (Map.fromList [(key,status) | (key,status,_) <- outcomes],
    [product' | (product',_,_) <- selected], publish)
  where
    retained = preparedRetainedOriginals productContext
    issue timing key name owner groups = do
      interface <- timeDetailPhase timing "module_products.interfaces" (snd key) $
        originalInterfaceBody originalInterfaces owner
          >>= maybe (fail "original product interface lacks its captured artifact") pure
      sidecar <- case Map.lookup owner retained of
        Just original -> do
          let (iface,path,seal) = admittedOriginalInterface original
          captured <- canonicalProofOriginalBody (admittedOriginalProof original) path seal
          unless (artifactSha256 captured == seal && artifactSha256 interface == exactSha256 iface)
            (fail "retained original interface or package capture changed")
          pure captured
        Nothing -> do
          roots <- case Map.lookup name packageRoots of
            Nothing -> ioError (userError
              ("resolved direct package import inventory missing for " ++ moduleNameString name))
            Just selected -> pure selected
          original <- maybe (fail "fresh original product lacks its captured finalization") pure
            (Map.lookup key finalized)
          let (iface,_,_) = localFinalizedInterface original
          unless ((exactUnit iface,exactModule iface) == key
              && exactSha256 iface == artifactSha256 interface
              && localFinalizedPackageEvidence original == roots)
            (fail "fresh original package evidence differs from its captured finalization")
          pure (localFinalizedPackageBody original)
      when (BS.length (artifactBytes sidecar) > 4 * 1024 * 1024) $
        ioError (userError "direct package import witness exceeds four MiB")
      (reused,encoded,publish) <- encodeSettledModuleProduct (preparedRowCache productContext) groups interface
      let observation = do
            raw <- preparedRawProducts productContext
            case filter ((== owner) . rawOriginalProductOwner) raw of
              [selected] -> rawProjectionObservation selected
              _ -> Nothing
      pure (key, ProductReady, Just ((ObservedOriginalProduct encoded interface sidecar observation,groups),reused,publish))

-- Interface-only captures emit the same valid inventory framing with no native
-- rows. Product absence never prevents retaining the actual finalization.
writeProductInventory :: ProductInventory output -> FilePath -> [ObservedOriginalProduct] -> [(String,String,BS.ByteString)]
  -> IO ((FilePath,ArtifactBytes),(FilePath,BS.ByteString),output)
writeProductInventory delivery outDir products packageBundles = do
  timing <- readTimingEnabled
  let encodings = map originalProductEncoding products
      packagePath = outDir </> "module-package-imports.cbor"
      packageBytes = toStrictByteString (encodeListLen 3
        <> encodeString (T.pack "TPPKGBUNDLES") <> encodeWord 1
        <> encodeListLen (fromIntegral (length packageBundles))
        <> foldMap (\(unit, moduleName', sidecar) -> encodeListLen 3
          <> encodeString (T.pack unit) <> encodeString (T.pack moduleName')
          <> encodeBytes sidecar) packageBundles)
  let writeInventory :: ProductInventory a -> IO (FilePath,ArtifactBytes,Integer,a)
      writeInventory ArchiveInventory = do
        let path = outDir </> "module-products.cbor"
            body = captureArtifactBytes (encodeModuleProductInventory encodings)
        BS.writeFile path (artifactBytes body)
        pure (path,body,toInteger (BS.length (artifactBytes body)),())
      writeInventory (WorldRowInventory offered _) = writeWorldRowInventory timing outDir offered encodings
  (productPath,productBody,physicalBytes,transport) <- timeDetailPhase timing "module_products" "encode_products"
    (writeInventory delivery)
  when timing $ forM_ products $ \product -> do
    let (unit,owner,_,groups) = moduleProductInput (originalProductEncoding product)
    emitOriginalGroupWork timing Nothing AcceptedOriginalOutput (T.unpack unit) (T.unpack owner)
      (originalObservation product) (map projectedOriginalOrdinal groups) []
      (Just productPath) Nothing
  emitCount timing "original_inventory_written_bytes" (fromInteger physicalBytes)
  timeDetailPhase timing "module_products" "encode_package_bundles" $
    BS.writeFile packagePath packageBytes
  pure ((productPath,productBody),(packagePath,packageBytes),transport)

-- A later item can execute a quoter defined by an original retained here.
-- Keep its consumed source recipe at the same boundary as its native product,
-- rather than waiting for the frontend's postworker item certification.
issueFreshExecutionSource
  :: [FilePath] -> PreparedPipelineResult -> DependencyEvidence -> [ModuleProductEncoding]
  -> Map.Map (String,String) BS.ByteString -> ExactScope -> IO WorkerExecutionSource
issueFreshExecutionSource includes prepared evidence fullProducts productPackages scope
  | null fullProducts = pure (ExactExecutionSourceUnavailable NoFreshOriginals)
  | not (dependencyCacheSafe evidence && dependencySelectionComplete evidence) =
      pure (ExactExecutionSourceUnavailable IncompleteSourceEvidence)
  | otherwise = do
      compilation <- maybe (fail "fresh supporting original has no compiler transaction") pure
        (preparedExactCompilation prepared)
      let exactRows = compilationExactImports compilation
      if any (\((_,_,boot),edges) -> boot || any (\(_,_,isBoot,_) -> isBoot) edges) exactRows
        then pure (ExactExecutionSourceUnavailable UnsupportedSourceRecipe)
        else do
          origin <- normalise <$> makeAbsolute (compilationSource compilation)
          sourceBytes <- BS.readFile origin
          case [source | source <- dependencySources evidence, dependencySourcePath source == origin] of
            [source] | dependencySourceSha256 source == shaHex sourceBytes -> pure ()
            _ -> throwIO (ExecutionSourceChanged ("","compiler source recipe"))
          validateDependencyEvidence evidence
          source <- either (const (throwIO (ExecutionSourceUnsupported ("","compiler source recipe"))))
            (pure . T.unpack) (TE.decodeUtf8' sourceBytes)
          allRootsPresent <- and <$> mapM doesPathExist includes
          roots <- if allRootsPresent then mapM canonicalizePath includes else pure []
          fresh <- mapM freshIdentity fullProducts
          sourcePackages <- forM fullProducts $ \product' -> do
            let (_,owner,_,_) = moduleProductInput product'
            maybe (fail "fresh execution original lacks package witness") pure
              (Map.lookup (mkModuleName (T.unpack owner)) (pprPackageImports prepared))
          packages <- foldM retainPackage Map.empty (concatMap packageInterfaces sourcePackages)
          let freshKeys = Set.fromList (map executionIdentityKey fresh)
              originalIdentity product' = ExecutionSourceIdentity
                (originalUnit product') (originalModule product') (originalVersion product')
                (originalIfaceSha256 product') (originalProductSha256 product')
              retained = map originalIdentity (scopeRecipeOriginals scope)
                ++ [ExecutionSourceIdentity (candidateUnit candidate) (candidateModule candidate)
                    (candidateModuleVersion candidate) (candidateInterfaceSha256 candidate)
                    (candidateProductSha256 candidate) | candidate <- pprAcceptedCandidates prepared]
          inherited <- either throwIO pure (executionSourceInheritedOwners
            (scopeExecutionOwners scope ++ map snd (mapMaybe candidateExecutionSources
              (pprAcceptedCandidates prepared)))
            [original | original <- retained, executionIdentityKey original `Set.notMember` freshKeys])
          let normalized = evidence
                { dependencySources = [row {dependencySourcePath = marker (dependencySourcePath row)}
                    | row <- dependencySources evidence]
                , dependencyModules = [node
                    { dependencyModuleSource = marker (dependencyModuleSource node)
                    , dependencyModuleImports = [edge
                        { dependencyImportSelected = marker <$> dependencyImportSelected edge }
                        | edge <- dependencyModuleImports node] }
                    | node <- dependencyModules evidence] }
              marker path | path == origin = "@generated-source"
                          | otherwise = path
              recipe = ExecutionSourceRecipe (scopeProducerSha256 scope) (Just (scopeSemanticSha256 scope))
                roots (origin,source) normalized
                (map snd (Map.toAscList (Map.fromList
                  [(executionIdentityKey (executionOwnerIdentity owner'),owner')
                  | owner' <- map (\original -> ExecutionSourceOwner original True Nothing) fresh ++ inherited])))
                [((unit,name), Set.toAscList (Set.fromList [(importedUnit,imported)
                    | (_,imported,False,importedUnit) <- edges]))
                  | ((unit,name,False),edges) <- exactRows]
                [(packageUnit root,packageModule root,packagePath root,packageSha256 root)
                  | root <- Map.elems packages]
          issued <- if allRootsPresent then either throwIO pure (issueExecutionSourceRecipe recipe)
            else pure Nothing
          pure $ case issued of
            Just graph -> ExactExecutionSourceAvailable graph
            Nothing -> ExactExecutionSourceUnavailable
              (if allRootsPresent then UnsupportedSourceRecipe else UnavailableSourceRoot)
  where
    freshIdentity product' = do
      let (unitText,ownerText,interfaceBytes,_) = moduleProductInput product'
          unit = T.unpack unitText
          owner = T.unpack ownerText
      sourceDigest <- case [dependencySourceSha256 source
          | node <- dependencyModules evidence
          , dependencyModuleUnit node == unit, dependencyModuleName node == owner
          , source <- dependencySources evidence
          , dependencySourcePath source == dependencyModuleSource node] of
        [sha] -> pure sha
        _ -> fail "fresh execution original lacks one consumed source witness"
      packageBytes <- maybe (fail "fresh execution original lacks issued package bytes") pure
        (Map.lookup (unit,owner) productPackages)
      let nativeBytes = moduleProductBytes product'
          expected = ExecutionSourceIdentity unit owner
            (exactProgramProductVersionFromDigest scope unit owner sourceDigest interfaceBytes nativeBytes packageBytes)
            (shaHex interfaceBytes) (digestHex (moduleProductDigest product'))
      case [ExecutionSourceIdentity unit owner (originalVersion original)
              (originalIfaceSha256 original) (originalProductSha256 original)
            | original <- scopeProducts scope
            , (originalUnit original,originalModule original) == (unit,owner)] of
        [original] | original == expected -> pure original
        [] -> pure expected
        _ -> throwIO (ExecutionSourceConflicting (unit,owner))
    retainPackage selected root =
      let key = (packageUnit root,packageModule root)
      in case Map.lookup key selected of
        Nothing -> pure (Map.insert key root selected)
        Just previous | previous == root -> pure selected
        _ -> throwIO (ExecutionSourceConflicting key)


exactProgramProductVersionFromDigest :: ExactScope -> String -> String -> String -> BS.ByteString -> BS.ByteString -> BS.ByteString -> String
exactProgramProductVersionFromDigest scope = productVersionFromDigests
  (unhexDigest (scopeProducerSha256 scope)) (unhexDigest (scopeSemanticSha256 scope))

productVersionFromDigests :: BS.ByteString -> BS.ByteString -> String -> String -> String
  -> BS.ByteString -> BS.ByteString -> BS.ByteString -> String
productVersionFromDigests producer semantic unit owner sourceDigest iface productBytes packages = digestHex (SHA256.finalize (foldl' frame SHA256.init fields))
  where
    fields = ["tidepool-exact-source-home-v2", producer, semantic
      , TE.encodeUtf8 (T.pack unit), TE.encodeUtf8 (T.pack owner)
      , unhexDigest sourceDigest, iface, productBytes, packages]
    frame context bytes = SHA256.update (SHA256.update context prefix) bytes
      where
        prefix = BS.pack [fromIntegral ((fromIntegral (BS.length bytes) :: Word64) `shiftR` shift)
          | shift <- [56,48..0]]

digestHex :: BS.ByteString -> String
digestHex = concatMap (\byte -> let digits = showHex byte "" in replicate (2 - length digits) '0' ++ digits) . BS.unpack

unhexDigest :: String -> BS.ByteString
unhexDigest [] = BS.empty
unhexDigest (first:second:rest) = case readHex [first,second] of
  [(byte,"")] -> BS.cons byte (unhexDigest rest)
  _ -> error "admitted digest is not hexadecimal"
unhexDigest _ = error "admitted digest is not even length"

