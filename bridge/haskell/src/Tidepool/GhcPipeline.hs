{-# LANGUAGE GADTs #-}
{-# LANGUAGE RankNTypes #-}
{-# LANGUAGE ScopedTypeVariables #-}

module Tidepool.GhcPipeline
  ( PipelineSelection(..), PreparedModuleCompletion, PreparedModuleCompletionInputs(..), PreparedModuleObserver(..)
  , PreparedPipelineResult, pprPipelineResult, pprModules, pprFrozenSiblings, pprProductInterfaces, pprFinalizedModules, pprCompletedModuleInterface, preparedJsonSourceOrigins, pprCanonicalOriginalInputs, pprAcquiredCanonicalOriginals
  , CheckedPublicModuleResult, checkedPublicModuleIdentity, checkedPublicModuleEvidence
  , WorldModulePolicyFailure(..), WorldModulePolicy(..)
  , PhasePreparationWork(..), pprPhasePreparationWork
  , pprPackageSource, pprPackageImports, pprCandidateAdmissions, pprOriginalBindings, pprOriginalReferences, pprReuseContext
  , AdmittedSourceCandidate, pprNativeInputBasis, pprAcceptedCandidates, preparedCandidateOriginal, preparedCandidateProof, preparedCandidateRoots, revalidatePreparedCandidateInputs, PreparedSegmentProductsResult(..), TypedSegmentPreparation, CheckedEnvironmentResult(..)
  , PreparedDependencies, PreparedSourceRoute(..), preparedSourceRoute
  , preparedFreshDependencies, preparedExactCompilation, preparedHomeRequirements
  , runPipelineSelected, runPipelineSessionSelected
  , runPipelineSelectedRetaining
  , CompilerProducerIdentity, captureCompilerProducerIdentity
  , NativeProductProvenance, nativeProductProducer, nativeProductProfile
  , NativeProductConfigurationUnavailable(..), scopedNativeProductProvenance
  , captureSupportedPackageProfile
  , CompilePurpose(..), CompilePurposeConflict(..), normalizeCompilePurpose
  , PipelineResult, prBindingFacts, BindingFacts, bindingGroupCount, bindingHasIO, bindingHasName, prHscEnv, prShippedSources, prInjectedSessionInterfaces, prProducedSessionInterfaces
  , prCanonicalInterfaceAdmissions, prCapturedType, prCheckedBinderPins, prResultType, prWarnings, prWarningDiagnostics
  , prTargetRdrEnv, prTargetTcGblEnv, prPrivateDriverInstanceOwners
  , generatedScaffoldRecipe
  , FinalizedModule, finalizedHomeModInfo, finalizedTidyGuts
  , WorldSourceOriginal, acquireWorldSourceOriginal, worldSourceOriginalFinalization, worldSourceOriginalPackages, capturePreparedSourceOriginals
  , FinalizedExecutionFailure(..)
  , RetainedCompilerArtifact, retainedCompilerInterface, retainedCompilerArtifactClosure
    -- * Bound-value type analysis
  , stripMonadHead, isClosureType, renderType
  , splitTupleType
  , cellExpressionPlans, cellExpressionEvidence, cellCheckedBinderSignatures, satisfiesCapturedConstraint
  , checkCellInstances, activationPreviewInputType
  , GeneratedInstanceRecipe, generatedInstanceRecipe, cellGeneratedInstanceRecipe
  , withGeneratedInstanceRecovery
    -- * Resident session
  , CompilerTransactionFailure(..)
  , withResidentPipelineSelected
  , withResidentPipelineSelectedRequests
  , CompilerScope, scopedCompile, scopedCompileCompleted, scopedReadExactScope, scopedRunGhc, scopedParserFlags, SessionMode(..), scopedSessionMode
  , scopedEnsureWorld, scopedReadHeldWorld, scopedQueryWorld, scopedPlanWorldCell, scopedValidateWorldCell, scopedCompileWorldCell, scopedCommitWorldDependencies, HeldWorldQueryBinding
  , HeldWorldCellAdmission, heldWorldCellQuestion, heldWorldCellPlan, heldWorldCellSlots
  , HeldWorldCellStage, scopedPrepareWorldCellStage, heldWorldCellStagePlan, heldWorldCellStageItems, heldWorldCellStageOffset, heldWorldCellStagePath, heldWorldCellStageTypedSource, heldWorldCellStageOriginal
  , HeldWorldCellItem, heldWorldCellItemOrdinal, heldWorldCellItemSlot, heldWorldCellItemSourceDigest
  , WorldCellRefusal(..)
  , WorldCellStageIdentity(..), encodeWorldCellStageIdentity, worldProductContextDigest
  , WorldProductIdentity, worldProductIdentityDigests, worldProductStageIdentity, compiledWorldProductIdentity
  , WorldMaterialization, worldMaterializationSources, materializeWorldSources, worldMaterializationCharge, retainWorldMaterialization, releaseWorldMaterialization
  , worldMaterializationOwners, emitWorldAcquisitionRejection
  , CompletedCompilerResult, completedCompilerResult, completedCompilerRecovery, completedCompilerGuard
  , PendingRecoveryPublication, ClaimedRecoveryPublication, completedCompilerPublication
  , claimRecoveryTerminal
  , claimRecoveryPublication, publishRecoveryPublication, publishCompilerOnlyRecovery, publishCompilerOnlyPreparation
  , completedCompilerWorldCompletion, completedCompilerWorldStage, CompiledWorldStage, acquireCompiledWorldSourceBody, acquireCompiledWorldSourceUnits, compiledWorldFinalizations, withCompiledWorldStage, withCompiledWorldStageRecovery, withCompiledWorldInputs, withCompiledWorldNativeCoordinates, inheritCompiledWorldCanonicalRecovery, compiledWorldHomeSharing, compiledWorldOriginal, requireSameCompiledWorldStage, finishCompiledWorldStage, compiledWorldStageCompletion, WorldCompilerCompletion, worldCompilerCompletionInputs, worldCompilerCompletionDependencies, worldCompilerCompletionPlannedDeclaration, requireWorldProductPredecessor, requireWorldProductInputs
  , WorldCellInputs, worldCellSingleExecutableStage, worldCellDependencyBasis, worldCellRetainedGenerations, worldCellCompilerInputReferences, worldCellSourceSnapshot, worldCellSourceLength, worldCellResidentSource, worldCellSourceImportRoles, worldCellExactImports, worldCellSourceSelection, worldCellSources, worldCellTypeInterfaces, worldCellSelectedInterfaces
  , WorldCellInputReference, encodeWorldCellInputReference, worldCellInputReferenceBinding, selectWorldCellExecutionInputReferences
  , PendingWorldDependencies
  , CompilerScopeRunner, withResidentCompilerScopes, withConcurrentCompilerScopes
  , RecoveryWorkspace, compilerPackagePreparation, compilerPackageExpansion, compilerFatIface, compilerOwnerIface
  , compilerPreparedBodies, compilerOriginalProjections, compilerPreviewSharing
  , withScopedExactInterfaceTransaction
  , withExactInterfaceTransaction
  ) where

import Tidepool.StageNativeInventory
  ( StageNativeInputBasis, basisOriginalBindings, basisWorldOriginalReferences )
import Tidepool.StageNativeInventory.Internal
  ( AdmittedSourceCandidate(..), CandidateLoading(..), AdmittedNativeInput(..), AdmittedNativeModule(..)
  , StageNativeInputBasis(..) )
import Tidepool.RequestCompletion
  ( Completion, CleanupStage(CompilerScopeRestore), captureCompletion, withCompletionRelease
  , attemptReleases, appendCleanupFailures, asCleanupFailures, finishCompletion, completionResult, BodyOutcome(..) )
import Tidepool.WorldImportBasis
  ( SourcelessDemandScope(..), PhysicalSourceDemandScope(..)
  , PendingWorldPhysicalSource(..), WorldImportCandidate(..), WorldImportPath(..)
  , classifyWorldImportScopes, WorldImportOwner, WorldImportReach
  , reachWorldImports, reachedOwners, coversTypeOwners, mergeWorldImportCandidates )

import GHC hiding (typeKind)
import GHC.Driver.Main (hscDesugar, hscDesugar', hscSimplify, hscMaybeWriteIface, batchMsg, hscTidy, hscCompileCoreExpr', loadIfaceByteCode, generateFreshByteCode, mkCgInteractiveGuts)
import GHC.Driver.Pipeline (compileOne')
import GHC.Driver.Pipeline.Execute (runPhase)
import GHC.Driver.Pipeline.Phases (TPhase(..), PhaseHook(..))
import GHC.Driver.Hooks (Hooks, hscCompileCoreExprHook, hscFrontendHook, runPhaseHook, runMetaHook)
import GHC.Data.StringBuffer (stringToStringBuffer, hGetStringBuffer)
import qualified GHC.Data.Maybe as MaybeErr
import GHC.Driver.Backend (backendGeneratesCode, backendWritesFiles, backendCanReuseLoadedCode)
import GHC.Driver.Env (hscUpdateFlags, hscUpdateHPT, hsc_HPT, hsc_home_unit, runHsc')
import GHC.Driver.Env.Types (HscEnv(hsc_mod_graph, hsc_unit_env, hsc_logger, hsc_dflags, hsc_FC, hsc_targets, hsc_hooks, hsc_interp, hsc_package_base, hsc_type_env_vars, hsc_tmpfs))
import GHC.Driver.Monad (reflectGhc, reifyGhc, Session(..))
import GHC.Unit.Home.ModInfo (HomeModInfo(..), HomePackageTable, HomeModLinkable(..), emptyHomeModInfoLinkable, emptyHomePackageTable, justBytecode, addToHpt, lookupHpt, eltsHpt)
import GHC.Unit.Module.ModDetails (ModDetails, md_types)
import GHC.Unit.Module.Status (HscBackendAction(..))
import GHC.Types.ForeignStubs (ForeignStubs(NoStubs))
import GHC.Driver.Config.Diagnostic (initDiagOpts, initPrintConfig)
import GHC.Driver.Errors (printOrThrowDiagnostics)
import GHC.Iface.Load (loadInterface, WhereFrom(..))
import GHC.Rename.Names (renameRawPkgQual)
import GHC.Driver.Make (noModError, load', ModIfaceCache, newIfaceCache, filterModIfaceCache, addHmiToCache)
import qualified GHC.Linker.Loader as Linker
import GHC.Linker.Types (Linkable(..), linkableObjs, linkableLibs)
import GHC.Unit.Module.Env (moduleEnvElts)
import GHC.Runtime.Interpreter (stopInterp, purgeLookupSymbolCache)
import GHC.Runtime.Interpreter.Types
  ( Interp(..), InterpInstance(ExternalInterp), ExtInterp(ExtIServ), ExtInterpState(..)
  , InterpStatus(..), ExtInterpInstance(..), InterpProcess(..) )
import GHCi.Message (Pipe(..))
import Control.Concurrent.MVar (MVar, takeMVar, putMVar, modifyMVar_, readMVar, newMVar, withMVar)
import System.Process (waitForProcess, terminateProcess)
import System.Timeout (timeout)
import GHC.Iface.Make (mkIfaceTc, mkPartialIface, mkFullIface)
import GHC.Iface.Recomp (MaybeValidated(..), checkOldIface)
import GHC.Unit.Finder (initFinderCache)
import GHC.Unit.Module.ModIface (set_mi_extra_decls, mi_iface_hash)
import GHC.Unit.Module.Deps (imp_mods)
import GHC.Unit.Finder (FindResult(..), findImportedModule)
import Codec.CBOR.Encoding qualified as WorldEncoding
import qualified Tidepool.WorldSources as WS
import qualified Tidepool.WorldSourceGraph as WG
import Codec.CBOR.Write (toStrictByteString)
import GHC.Iface.Tidy (mkBootModDetailsTc)
import GHC.Types.SourceFile (HscSource(..))
import GHC.Types.Error (MessageClass(..), mkLocMessage, getMessages, mkMessages, errMsgDiagnostic, errMsgSeverity, unionMessages)
import GHC.Types.SourceError (SourceError, srcErrorMessages, throwErrors, throwOneError)
import GHC.Parser.Header (getImports)
import GHC.Driver.Config.Parser (initParserOpts)
import GHC.Driver.Errors.Types (GhcMessage(..))
import GHC.Tc.Errors.Types
  ( TcRnMessage(..), TcRnMessageDetailed(..), DeriveInstanceErrReason(..)
  , SolverReportWithCtxt(..) )
import GHC.Tc.Errors.Types qualified as TcError
import GHC.Utils.Logger (LogAction, makeThreadSafe, pushLogHook)
import Tidepool.TypedSegment (TypedSegmentPlan, GeneratedSegmentOperations, TypedSegment, PendingTypedSegment, TypedSegmentFailure(..),
  pendingSegmentItems, pendingSegmentSupportRoots, typedItemRoot, typedItemCaptures, typedCaptureType, validateSegmentChecker, captureTypedSegment, captureTypedExpression, closeTypedSegment, installTypedSegmentRoots)
import Tidepool.TypedSegment.Source
  ( rewriteParsedSegmentRoot, moduleDemandHasBashQuotes, moduleInputOccurrencesWithBash, lowerModuleBashQuotes, moduleImportRequests, prepareSegmentDemand, prepareModuleDemand
  , prepareResidentSegmentDemand, installResidentBody, residentBodyWarnings
  , ParsedModuleDemand, moduleDemandCapturedImports, segmentModuleDemand, moduleDemandMatchesSource, annotateModuleDemand, projectRefinedDemandImports, ObservationOperand(..), validateObservationContribution
  , SegmentDemandScope, newSegmentDemandScope, updateSegmentDemandScope, associateSegmentDemandName )
import Tidepool.BashQuote
  ( BashQuoteProducerObservation, observeFreshBashQuoteInterface, observeAdmittedBashQuoteInterface
  , bashQuoteProducerDependencies, bashQuoteQuoterOwner, bashQuoteRequiredOwners, capturePrefixBashQuoteSources )
import Tidepool.DiagJson (Diag(..), DiagSeverity(..), SourceRejection(..), InputRejection(..), DependencyLoadFailure(..), dependencyDiagnostic, diagsFromMessages, renderDiag, spanOf)
import GHC.Data.FastString (unpackFS, mkFastString)
import GHC.Fingerprint.Type (Fingerprint)
import GHC.Utils.Fingerprint (fingerprintByteString, fingerprint0)
import GHC.Unit.Module.Graph (mgModSummaries', ModuleGraphNode(..), NodeKey(..), ModNodeKeyWithUid(..), mkNodeKey, nodeDependencies)
import GHC.Unit.Home (homeUnitAsUnit, homeUnitId, isHomeUnit)
import GHC.Unit.Env (UnitEnv(..))
import GHC.Types.PkgQual (RawPkgQual(NoRawPkgQual))
import GHC.Unit.Types (unitString, unitIdString, stringToUnit, toUnitId, GenWithIsBoot(..), IsBootInterface(..))
import GHC.Data.Graph.Directed (flattenSCCs)
import GHC.Driver.Session
  ( updOptLevel, gopt_set, gopt_unset, xopt
  , augmentByWorkingDirectory, getOpts
  , WarningFlag
      ( Opt_WarnMissingFields
      , Opt_WarnIncompletePatterns
      , Opt_WarnIncompleteUniPatterns
      , Opt_WarnMissingHomeModules
      , Opt_WarnUnusedPackages
      )
  , wopt, wopt_set
  , packageFlagsChanged
  , PackageFlag(..), PackageArg(..), ModRenaming(..)
  , PackageDBFlag(..), PkgDbRef(..), ParMakeCount(..) )
import GHC.Settings (toolSettings_opt_P)
import GHC.Utils.TmpFs (TempDir(..), forkTmpFsFrom, cleanTempFiles)
import GHC.Unit.Module.ModGuts (ModGuts(..), CgGuts(..))
import GHC.Core (CoreBind, CoreExpr, Bind(..), Expr(..), Alt(..))
import GHC.Core.FVs (exprSomeFreeVars)
import qualified Data.Set as Set
import qualified Data.Map.Strict as Map
import qualified Data.Text as Text
import qualified Data.Text.Encoding as TextEncoding
import qualified Data.ByteString as BS
import qualified Data.ByteString.Char8 as BS8
import qualified Crypto.Hash.SHA256 as SHA256
import Data.Char (digitToInt, ord)
import qualified Data.Graph as Graph
import GHC.Platform (genericPlatform)
import GHC.Utils.Outputable
  ( renderWithContext, defaultSDocContext, ppr, SDocContext(..), Outputable, showSDocUnsafe
  , mkUserStyle, NamePprCtx(..), QualifyName(..), Depth(..), PromotionTickContext(..) )
import GHC.Types.Id (idName, setIdExported, isDataConId_maybe)
import GHC.Types.Avail (availNames)
import GHC.Core.Type
  ( mkInvisForAllTys
  , mkInvisFunTys
  , splitAppTy_maybe
  , splitTyConApp_maybe
  , splitFunTy_maybe, splitFunTys
  , mkTyVarTy, typeKind, tyCoVarsOfType
  )
import GHC.Core.TyCo.Compare (eqType)
import GHC.Core.TyCo.FVs (scopedSort, tyConsOfType)
import GHC.Core.TyCon (isTupleTyCon, tyConDataCons_maybe, unwrapNewTyCon_maybe, tyConUnique, tyConName)
import GHC.Types.SrcLoc (mkRealSrcSpan, mkRealSrcLoc)
import GHC.Core.Class (className)
import GHC.Core.InstEnv (is_cls, is_tys)
import GHC.Core.FamInstEnv (fi_fam, fi_tys)
import GHC.Core.Predicate (mkClassPred, getClassPredTys_maybe, isCoVarType)
import GHC.Builtin.Names (gHC_PRIM, fUNTyConKey, unrestrictedFunTyConKey, genClassKey, repTyConKey)
import GHC.Builtin.Types (zonkAnyTyCon)
import GHC.Core.DataCon (dataConRepArgTys)
import GHC.Data.Bag (listToBag)
import GHC.Tc.Solver (tcCheckGivens, tcCheckWanteds)
import GHC.Tc.Solver.InertSet (emptyInert)
import GHC.Tc.Utils.Monad (initTcWithGbl, initIfaceCheck, getGblEnv)
import GHC.Tc.Gen.Splice (defaultRunMeta)
import GHC.Tc.Utils.TcMType (newEvVars)
import GHC.Core.TyCo.Rep (Scaled(..), Type(..))
import GHC.Types.Unique.Set (UniqSet, nonDetEltsUniqSet, emptyUniqSet, addOneToUniqSet, elementOfUniqSet, unionManyUniqSets)
import GHC.Tc.Utils.TcType (tcSplitSigmaTy)
import GHC.Types.TypeEnv (typeEnvIds)
import GHC.LanguageExtensions.Type qualified as LangExt
import GHC.Tc.Types (FrontendResult(..), TcGblEnv, tcg_mod, tcg_th_coreplugins, tcg_import_decls, tcg_dependent_files, tcg_binds, tcg_rdr_env, tcg_type_env, tcg_imports, tcg_keep)
import GHC.Types.Name.Set (extendNameSetList)
import GHC.Types.Name.Reader (GlobalRdrEnv, RdrName(..), rdrNameOcc)
import GHC.Types.Name.Ppr (mkNamePprCtx)
import GHC.Types.Name (nameOccName, nameUnique, mkInternalName, nameModule_maybe)
import GHC.Types.Name.Occurrence (mkTyVarOcc, occNameString, isTcOcc, isSymOcc, mkVarOcc)
import GHC.Types.Unique.Supply (UniqSupply, mkSplitUniqSupply, takeUniqFromSupply)
import GHC.Types.Var (isId, mkTyVar, mkTyVarBinder)
import GHC.Types.Var.Set (isEmptyVarSet)
import Language.Haskell.Syntax.Specificity (Specificity (SpecifiedSpec))
import Control.Applicative ((<|>))
import Control.DeepSeq (deepseq, force)
import Tidepool.Metadata (BindingFacts, bindingGroupCount, bindingHasIO, bindingHasName, captureBindingFacts, captureSourceBindingFacts, mergeBindingFacts, captureBindingModuleReferences)
import Control.Concurrent (myThreadId, ThreadId, getNumCapabilities)
import qualified Data.Sequence as Seq
import Control.Exception
  ( Exception, SomeException, SomeAsyncException, fromException, finally, onException, bracket, bracket_, mask, mask_, uninterruptibleMask_, try, catch, throw, throwIO, IOException, evaluate )
import Data.Maybe (fromMaybe, isJust, isNothing, catMaybes, mapMaybe)
import Data.Bits ((.|.))
import Data.List (find, insertBy, isInfixOf, isPrefixOf, nub, nubBy, sort, sortOn, intercalate, foldl')
import Data.Containers.ListUtils (nubOrd)
import Data.IORef (IORef, atomicModifyIORef', newIORef, modifyIORef', readIORef, writeIORef)
import Numeric (showHex)
import System.Environment (lookupEnv)
import System.Mem.StableName (StableName, makeStableName)
import System.FilePath (takeFileName, takeDirectory, takeExtension, dropExtension, isAbsolute, normalise, pathSeparator, (</>))
import Data.Time.Clock (getCurrentTime)
import System.Directory (canonicalizePath, createDirectory, createDirectoryIfMissing, doesDirectoryExist, makeAbsolute, doesFileExist, getModificationTime, getTemporaryDirectory, removeDirectoryRecursive)
import System.Posix.Temp (mkdtemp)
import System.IO (hClose)
import Tidepool.ArtifactBytes (ArtifactBytes, FileOffer, DeliveredArtifact, artifactBytes, artifactSha256, artifactLength, captureArtifactBytes)
import Tidepool.RequestInputs (capturedRequestInputToken)
import Tidepool.BoundedRead (readFileAtMost)
import Control.Monad.IO.Class (liftIO)
import Control.Monad (forM, forM_, when, unless, filterM, foldM, void, guard, (>=>))
import Data.Data (Data, cast, gmapQ)
import Data.Foldable (toList)
import Data.Unique qualified as RequestUnique
import Data.Word (Word64)
import Tidepool.CborEncode (encodeCellOut)
import Tidepool.Binders (analyzeOrderedCellWithFlags, analyzeOrderedCellWithImports, sourceModuleFlags, renderCellSplitError, CellAnalysisItem(..), CellBindingForm(..), TurnKind(..), StmtBinders(..), cellInferenceSegments, CellSourceSpan(..), PreparedTypedSegmentSource, preparedTypedSegmentPlan, preparedTypedSegmentOperations, SegmentTemplate(..), issueTypedSegmentScaffold, prepareWorldTypedSegmentSource, CheckedBinderPin(..), CellSourcePlan(..), SourcePrologue(..), LocatedPragma(..), LocatedImport, ImportIntent(..), CellGenericDeclaration(..), CellStructuralDisplayTarget(..), CellExpressionPlan(..), ExpressionLiftPlan(..), GeneratedInstanceFailure(..), retryCellInstancePlan, cellAnalysisSource, cellPlanGenericDeclarations, cellPlanStructuralDisplayTargets)
import Tidepool.CheckedCell (CheckedSignature, captureCheckedSignature, rewriteHostInputType, rewriteRequestTypes
  , NativeParsedModule, unannotatedModule, nativeParsedModule, nativeImportSyntax, mapNativeModule, typecheckNativeModuleWithDiagnostics, typecheckSegmentExpressionWithDiagnostics
  , ResolvedNativeSlots, resolveNativeAnnotations, annotateNativeModule)
import Tidepool.FinalizedModule (FinalizedModule, sameFinalizedInterfaceOwner, CompletedModuleInterface, newFinalizedModule, finalizedHomeModInfo, finalizedTidyGuts, homeInterfaceUsageOwners)
import Tidepool.FinalizedModule.Internal (retainCompletedModuleInterface)
import Tidepool.FinalizedModuleArtifacts
  ( FinalizedModuleArtifacts, FinalizedModuleCapture
  , LocalFinalizedAdmission, finalizedLocalAdmissions, localFinalizedInterface
  , localFinalizedRequirements, localFinalizedCore
  , CaptureIssuer, captureIssuer, localCaptureIssuer, localFinalizedPackageEvidence, finalizedInterfaceSeals )
import Tidepool.HomeProducts (canonicalOriginalInputEntries)
import Tidepool.HomeProducts.Internal
  ( CycleInterfaceViews, withCompilerInterfaceViews, compilerInterfaceDirectory
  , materializeCapturedInterfaceView, backedInterfaceLocation, registerBackedInterface )
import Tidepool.HomeProducts
  ( CandidateCoreFailure(..), CanonicalOriginalInputs, CanonicalOriginalInput, captureCanonicalOriginalInputs
  , lookupCanonicalOriginalInput, canonicalOriginalHome, canonicalOriginalProof
  , canonicalOriginalPackages, OriginalVersion, originalVersionOwner, SourceReceipt, sourceCapture, sourceOriginal, matchSourceReceipt
  , LiveOriginal, admittedLiveOriginal, liveOriginalVersion, liveFinalization, AdmittedFinalizedOriginal
  , admittedOriginalModule, admittedOriginalProof
  , materializeCanonicalOriginalView )
import Tidepool.HomeProducts
  ( hydrateCandidateHomeProductsWithOriginalsUsing, validateCandidateCompilerViewProfile, materializeCandidateCompilerView, admittedCompilerInterface
  , validateCandidateInterfaceRequirements, validateCapturedAdmittedCore )
import Tidepool.CompileInputPolicy (pluginInputIssues)
import Tidepool.PlannedDeclaration
  ( PlannedDeclaration, plannedModule, plannedSource, plannedSourceImports, plannedSourceLineOffset, plannedCheckPlan, certifyPlannedDeclaration, plannedOriginalOwner, preparePlannedDeclaration, installPlannedDeclaration, originalDeclarationWrapper, replaceTemplateModuleHeader, PlannedDeclarationInventory, plannedDeclarationImportInventory )
import Tidepool.DeclarationJoin (DeclarationExport)
import Tidepool.CheckedPrefixImports
  ( refineParsedDeclarationImports, refineProgramDeclarationImports, selectedImportNames
  , CompletedValueAliases, completedValueAliasIds, hydrateCompletedValueAliases, transformCompletedValueAliases )
import Tidepool.FamilyConsistency (validateCompilationFamilies, validateEnvironmentFamilies)
import Tidepool.HostBindingAuthority (hostBindingOriginsRequired)
import Tidepool.TypePolicy (nominalHeadsOfType, stabilizeEffectRows)
import Tidepool.ExtractUtil (boundedUtf8, trySynchronous)
import Tidepool.Logging
  ( compilerDiagnostic, privateLogHook, captureDiagnosticScope, inDiagnosticScope, LogLevel(LogTrace, LogDebug, LogWarn), LogValue(..), logEvent, logTrace, loggerEnabled, readLogger )
import Tidepool.QuasiQuoteOccurrences (quasiQuoteOccurrences)
import Tidepool.Introspection (normalizeInspectionWildcards, withInspectionWork, runWorldInspectionGhc, inspectPublicModuleExports, encodeInspectionResults, InspectionResult(..), StructuredQueryError(..), isCleanModuleLookupMiss)
import Tidepool.ExtractRequest
  ( RequestDirectory(ProcessDirectory), requestWorkingDirectory, resolveRequestPath
  , ExactInputsRequest(..), ExactInputsAcquisition(..), validExactInputsRequest, EnsureExactInputsOutcome(..), ExactInputsRejection(..)
  , WorldResidency(..), WorldNonRetentionReason(..), WorldAcquisitionMiss(..)
  , WorldQueryRequest(..), WorldQueryQuestion(..), WorldPublicQuestion(..), publicQuestionInspection, publicQuestionIsType, WorldObservationQuery(..), InspectionRequest(..), StructuredInspection(..), StructuredNameScope(..)
  , WorldCellSyntax(..), WorldCellPlanRequest(..), WorldCellPrepareRequest(..), WorldCellOperandRequest(..), WorldCellRecipe(..), encodeWorldEnvironment, PlannedCellSlot(..)
  , StructuredNameNamespace(..), InspectionProvenance(..) )
import Tidepool.Session
  ( SessionModule(..), SessionModuleKind(..), SessionScope(..)
  , Generation(..), sessionModuleString, capturedSessionInterfaceEvidence
  , isSessionScopeActive, injectSessionScopeWithCaptures, CapturedSessionInterface, capturedSessionInterface, capturedSessionInterfaceBody, capturedSessionCompilerProduct, renderSessionModule
  , scaffoldTargetName, scaffoldOutputBase, evalUserBinder, parseSessionModule, isReservedSessionModuleName
  )
import Tidepool.Timing
  ( CompilerTimingOwner(..), CompilerTimingPhase(..), CompilerWorkCount(..)
  , withCompilerTiming, measureCompilerTimingPhase, countCompilerWork
  , readTimingEnabled, timeSection, timePhase, emitPhase, emitCount
  , timeDetailPhase, timeTaskDetailPhase, TaskOwner(..), TaskComponent(..), ResourceTimingStart, beginResourceTiming, endResourceTiming
  , monotonicTime, elapsedMs
  , emitCompileSummary, emitModuleTiming, emitModuleInterfaceTiming
  , InterfaceStage(..), InterfaceReuse(..), measureModuleInterface
  , newTimingRequestIdentity
  , ReuseContext(..), ReuseModule(..), ReuseStage(..), ReuseDecision(..), ReuseReason(..)
  , ReuseVersionKind(..), emitReuse, emitReuseComplete, emitCheckOnlyReuseApplicability
  , WorldRetentionEvent(..), emitWorldRetention
  , readMemoTraceEnabled, MemoSelectionState(..), MemoSelectionTrace(..), MemoExecutableTrace(..)
  , emitMemoCycleGraph, emitMemoMissTrace )
import Tidepool.PreparedJson (JsonSourceOrigins, captureCompletedJsonSourceOrigins)
import Tidepool.PreparedRecovery
  ( PackageExpansions, emptyPackageExpansions, PackageExpansionWork, newPackageExpansionWork
  , freezePackageExpansions, rebasePackageExpansions )
import Tidepool.PreparedStg (PackagePreparationContext, newPackagePreparationContext, packagePreparationEnvironment, samePackagePreparationContext,
  PreparedBodySnapshot, freezePreparedBodyCache, thawPreparedBodyCache, restrictPreparedBodySnapshot, certifiedBodySnapshot, packagePreparedBodySnapshot, PreparedModule, PreparedModuleTask, pmModule, preparedUsesSiteAuthority, resolvePreparedSiteEnvironment, preparedSiteDependenciesMatch, preparedSiteDependenciesEquivalent, runPreparedModuleTask
  , SourcePreparation(..), preparedSourcePreparation, acquireSourceModule
  , PrivateDriver, tidyPrivateDriver, privateDriverGuts, privateDriverInstanceOwners, acquirePrivateDriver
  , HomeSharing(..), HomeOffer(..), HomeSupport, HomeSource(..), prepareSourceHome, certifyHomePreparation, pmHasOriginalRoster, pmCoverage, PreparedCoverage(..)
  , ActiveOriginals, newActiveOriginals, OriginalLowering(IndependentOriginal), shareOriginalLowering
  , newPreparedCanonicalModuleTaskPreparer, PreparedBodyReuse(..), PreparedBodyCache, newPreparedBodyCache, mergePreparedBodySnapshots, inheritPreparedBodyOwner, OriginalReceiver, ReboundOriginal, OriginalInheritance(..), inheritOriginalVersion, evictPreparedBodyMatching)
import Tidepool.FatIface
  ( FatIfaceSnapshot, freezeFatIfaceCache, thawFatIfaceCache, selectFatIfaceSnapshot, restrictFatIfaceSnapshot
  , OwnerInterfaceSnapshot, freezeOwnerInterfaceCache, thawOwnerInterfaceCache, selectOwnerInterfaceSnapshot, restrictOwnerInterfaceSnapshot
  , FatIfaceCache, newFatIfaceCache, mergeFatIfaceSnapshots, evictFatIfaceMatching
  , OwnerInterfaceCache, newOwnerInterfaceCache, mergeOwnerInterfaceSnapshots, evictOwnerInterfaceMatching)
import Tidepool.PreparedBuiltins (nullaryWorkerConstructor)
import Tidepool.ExecutionProjection
  ( OriginalProjectionSnapshot, freezeOriginalProjectionCache, thawOriginalProjectionCache, emptyOriginalProjectionSnapshot, issuedProjectionSnapshot
  , OriginalProjectionCache, newOriginalProjectionCacheWithRowOwner, mergeOriginalProjectionSnapshots, inheritOriginalProjectionSnapshot, inheritReboundOriginalProjections, evictOriginalProjectionMatching
  , preparedRootIdentity )
import Tidepool.CompilerExecution
  ( CompilerExecutionGrant, serialCompilerExecutionGrant, compilerModuleJobs
  , CompilerExecutor, sameCompilerExecutor, requireCompilerExecutorOpen, withCompilerExecutor, runCompilerTasksWithAttempt, dependencyClosedReuse )
import Tidepool.PreparedSites
  ( resolvePreparedSiblings, resolvePreparedInterfaceSiblings, preparedExecutableDependencies )
import Tidepool.ExecutionSchema (SymbolIdentity(..))
import Tidepool.Identity (stableVarId, nameSymbolIdentity)
import Tidepool.TurnSource (generatedScaffoldModuleName)
import Tidepool.ExecutionEncode (encodeSymbol)
import Tidepool.TypedSegment.Types (typedSegmentPlanDigest, TypedItemPlan(..), TypedItemPlacement(..), plannedItemGeneration, typedSegmentPlanItems)
import Tidepool.RetainedUnfoldings
  ( RetainedContext, retainedContext, ModuleUnfoldingPolicy
  , extendRetainedContext, withNativeDeclarationBoundary, moduleUnfoldingPolicyFor
  , installRetainedUnfoldingsPlugin
  , scopeRetainedModuleGraph, scopeRetainedSummaryHscEnv )
import Tidepool.DependencyEvidence
  ( DependencyEvidence(..), DependencySource(..), DependencyResolution(..)
  , DependencyCandidate(LiteralCandidate)
  , DependencyModule(..), DependencyImport(..), DependencyQualifier(..), ProductAvailability(..)
  , captureDependencySearchPath, dependencyCandidates, dependencyResolutionCandidates, revalidateDependencyResolutions
  , renderDependencyQualifier, sourceEvidenceWithFingerprint, selectedFreshHomeRequirements, revalidateDependencySources
  , dependencyEvidenceCharge )
import Tidepool.ExactHydration.Phase.Internal
import Tidepool.ExactHydration
  ( parseCapturedGeneratedImports, OriginalInterfaceArtifacts, originalInterfaceSha256, ExactIfaceArtifact(..), depanalSourceModules, packageInterfaceWays, PackageFinderFacts, newPackageFinderFacts, forkExactContextWithPackageFacts, retainClosedHomeContext, hydrateInterfaceInputs, hydrateInterfaceInputsForPhase, hydrateInterfaceInputsWithPriorForPhase, restoreCompletedInterfaceInputsForPhase, restoreHydratedInterfacePhase, bindHydratedInterfacePhase, bindAndMergeHydratedInterfacePhases, retainPhaseSelectedInterfaceInputs, installCompletedInterfaceInputsForPhase, advancePhaseHomeAuthority, advancePhaseAuthorityEnvironment, admitInjectedSessionPhase, hydratedExactEnvironment, hydratedExactInputs, hydratedExactInterfaces, hydratedOrdinaryInterfaces, restoreHydratedInterfaceEnvironment, hydratedInterfaceProduct, HydratedExactInterfaces, HydratedInterfaceClosure, emptyHydratedInterfaceClosure, hydratedClosureAsCapturedInputs, closureSelectionInputs, hydratedInterfaceProducts, selectHydratedInterfaceInputs, mergeHydratedInterfaceClosures, hydrateInterfaceInputsWithPrior, InterfaceInputFailure(..), PhaseHomeOperation(..), PhaseHomeConflictReason(..), phaseHomeMetadata, CapturedInterfaceInputs, capturedInterfaceInputs, captureCompletedInterfaceInputs, selectCapturedInterfaceInputs, selectCapturedInterfaceOwners, mergeCapturedInterfaceInputs, capturedSessionInterfaceFor, verifiedInterfaceProducts, verifiedExactInterface, verifiedExactInterfaceBody, exactInterfaceSummary, serializeOriginalInterface, exactHomeInstancesFor
  , ExactInterfaceOperations, exactInterfaceOperations
  , RequestIfaceDecoder, newRequestIfaceDecoder
  , readVerifiedExactIfaceClosureWithCheckedValuesReader, selectVerifiedExactInterfaces, selectVerifiedValueInterfaces
  , CheckedValueImportAuthority, noCheckedValueImports, checkedValueImportAuthorityFromVerified
  , checkedValueImportAuthorityFromCaptures, unionCheckedValueImports, admitsCheckedValueImport
  , GeneratedScaffoldRecipe, generatedScaffoldRecipe, captureGeneratedScaffoldSource
  , CapturedGeneratedImports, CapturedGeneratedScaffoldSource, capturedGeneratedScaffoldBytes, capturedGeneratedScaffoldText, capturedGeneratedScaffoldPath
  , capturedGeneratedImportSource, capturedGeneratedImportSyntax, capturedGeneratedImportOccurrences
  , capturedGeneratedImportOccurrenceSyntax, capturedGeneratedImportOccurrenceOrigin
  , CheckedTemplateImports(..), captureProtectedTemplateImportsAt, renderProtectedTemplateImports
  , generatedCheckingTemplateRecipe
  , generatedCheckingTemplateRecipeWithImportRendering, capturedResidentBody
  , GeneratedScaffoldImportAuthority, noGeneratedScaffoldImports, readGeneratedScaffoldImportAuthority, permitsGeneratedScaffoldImport, projectExactLexicalGraph )
import Tidepool.TurnSource (importRenderingSource, ImportOrigin(..))
import Tidepool.ImportAdmission (ExactCompilation, compilationScope, compilationExactImports, IssuedSourceImports, sourceImportsSnapshot, sourceImportsHomeRoles, writeCheckedExactCompilation)
import Tidepool.ImportAdmission.Internal
  ( ExactCompilation(..), CapturedImportAdmission(..), OrdinaryImportSource(..), ImportAdmissionContext(..)
  , ImportAttempt(..), ScopedImportAdmission(..), ResolvedImportAdmission(..), MatchedImportDriver(..), ImportDriverOccurrence(..)
  , ResolvedImportOccurrence(..), PreparedImportAdmission(..), CompletedImportAdmission(..)
  , CompletedFiniteImportAdmission(..), CompletedWorldImportAdmission(..), WorldImportCompletionIdentity(..), IssuedSourceImports(..) )
import Tidepool.ImportSyntax
  ( captureImportSyntax, matchDriverImports, beginImportRefinement, driverParsedModule
  , driverImportOccurrences, importOccurrenceId, importOccurrenceSpan, capturedParsedSource, refinedImportOccurrences )
import Tidepool.ImportSyntax.Internal
  ( LocatedImport(..), ImportOccurrenceId(..), DriverImportSyntax(..)
  , ImportOccurrenceRoot(..), importOccurrenceRoot, rootImportId, sameImportSourcePolicy )
import Tidepool.ExactScope
  ( ExactScope , scopeManifestPath, scopeProducerSha256, scopeLexical, scopeExecutionGraphs, scopeExecutionOwners, scopePurpose, scopeRequestTypes, scopeSourceSelectedOwners, scopeCompletedSourceOriginals, scopeInterfaces, scopeInterfaceEvidence, ExactScopePurpose(..), ExactProduct(..), ExactOriginalGroup(..), SourceSelectedOriginals(..), extendSourceSelectedOriginals, readExactScope, validateExactScopeEnvironment, scopeInterfaceBytes, scopeOriginalBytes, readScopedInterfaceClosure, scopeValueInterfaces
  , scopeAvailableOriginalProducts
  , ExactInputOwner, newExactInputOwner, readExactScopeWithOwner, validateExactScopeRequest
  , WorldInputReader, worldIfaceDecoder
  , WorldPrimaryDecoder, newWorldPrimaryDecoder, newWorldAdmissionReader
  , exactInputRetentionLimits, optionalInputByteLimit, originalImageCountLimit, commitWorldInputRetention
  , WorldPayloads, emptyWorldPayloads, retainWorldPayload, releaseWorldPayload
  , WorldInputFacts, WorldBinding, CapturedWorldSources, readWorldInputsWithOwner, readWorldSuccessorWithOwner, WorldSuccessorInputs, worldSuccessorFacts, worldSuccessorChangedAliases, worldInputsIdentity, worldInputsIdentityBytes, worldInputsProducer, worldInputsProfile
  , worldInputsCompilerIdentity, worldInputsCompilerIdentityBytes, worldInputsSources, worldSourceRoots, worldSourceFiles, worldSourceDomainSha256, worldInputsSourceModuleHints, worldInputsSamePrimary, worldInputsRetainedCharge, worldInputCharges, WorldInputCharges(..), worldInputsBindings, worldInputsBindingScope
  , worldInputsLexicalSurface, worldLexicalImportLines, worldLexicalDeclaration, worldDeclarationInterface
  , worldLexicalObservation, WorldObservationScaffold, worldObservationRequestTypes, worldObservationInputType
  , worldObservationFragment, worldObservationImports
  , worldBindingSymbol, worldBindingSessionVar, worldBindingScope, worldBindingGeneration, worldBindingRow, worldBindingRowFactCID
  , WorldOriginalReference, worldOriginalReferenceFor
  , worldBindingInterfaceArtifact, readWorldBindingInputs, worldInputsPrimaryIsEmpty, worldHasSelectedSource, worldHasSelectedPrimary, worldPrimaryKeysCoveredBy
  , WorldCellOperandInputs, readWorldCellOperandWithOwner, worldCellOperandExposure, WorldCellOperandExposure(..)
  , worldCellOperandBinding, worldCellOperandInterface, worldCellOperandBody, worldCellOperandPackages, worldCellOperandTypes, worldCellOperandCapturedInputs
  , WorldTypeClosureEntry, readWorldTypeInputs, mergeWorldTypeInputs, worldTypeEntryArtifact, worldTypeEntryEvidence, worldTypeEntryVerifiedInterface, worldTypeEntryInterface, worldTypeEntryPackages, worldTypeEntryInterfaceBody, worldTypeCanonicalInterfaceAdmission, WorldDeclarationBasis(..), VerifiedWorldDeclarationSurface, hydrateWorldDeclarationInputs, verifiedWorldDeclarationSourceHomes, verifiedWorldDeclarationTypeInputs, verifiedWorldDeclarationInterface, verifiedWorldDeclarationExports
  , WorldInputsFailure(..), WorldInputsFailureCause(..)
  , ActivationPreviewAdmission(..), scopeActivationPreview, scopePreviewSourceDomain
  , scopeIncludePaths
  , scopeExecutionNativeOwners, ExactInterfaceEvidence(..), CanonicalOrigin(..), canonicalOrigin, normalizeInterfaceEvidence )
import Tidepool.ExactScope
  ( ShippedSources(..), CanonicalInterfaceProof, CanonicalInterfaceAdmission(..), captureSourceOriginals, canonicalInterfaceInput, scopeCanonicalInterfaces
  , scopeSourceOriginalInterfaces, admittedInterfaceRequirements
  , validateCandidateCanonicalInterfaceProof, validateCandidateNativeCensus, captureCanonicalProofs, CanonicalInterfaceUse(..), canonicalProofInterfaceBytes, revalidateCanonicalProofInputs
  , canonicalCertificateSha256, scopeModuleInterfaceProofs, canonicalSourceSha256, canonicalSourceImports, isSourceOriginal )
import Tidepool.ExecutionSource
  ( ExecutionSourceGraph(..), executionGraphSha256, ExecutionSourceIdentity(..)
  , ExecutionSourceFailure(..), ExecutionSourceValidationStage(..), ExecutionSourceInterfaceReason(..)
  , ExecutionSourceRef(..), executionSourceClosure, executionIdentityKey
  , executionSourceGraphsFit
  , executionNodeIdentity, executionNodeModule, executionNodeSourceSha256, executionNodeRequirements )
import Tidepool.PackageWitness
  ( PackageImportEvidence(..), CompilerProvidedImport(..), emptyPackageImports, packageImportRootUsing, decodeCapturedPackageImports
  , PackageRootSource, observationPackageSource, servicePackageSource, withPackageRootObservationsUsing
  , validatePackageImportRoot
  , withPackageRootObservations, packageImportRootWithin, validatePackageImportRootWithin )
import Tidepool.PackageWitness
  ( captureSupportedPackageProfileWith, requireObservationPackageEnvironment
  , ServicePackageAssociation, readCompilerPackageBoot, validateCompilerPackageBoot
  , compilerPackageBootLibdir
  , servicePackageWorkerInstance, servicePackageProfile
  , validateCompilerPackageBootConfiguration
  , emitCompilerPackageBootAcknowledgement )
import Tidepool.ModuleCandidates
  ( ModuleCandidate(..), CandidateImport(..), CandidateQualifier(..), CandidateGroup(..), CandidateGlobal(..)
  , CapturedCandidateManifest, captureCandidateManifest
  , readCapturedModuleCandidatesWithGraphs, readModuleCandidatesWithGraphs
  , candidateExecutionSources, candidateOriginalIdentity )
import Tidepool.DependencyPlan
import Tidepool.WorkerServer (NativeDemandExchange, requireNativeDemandOwner)

-- | Selects the compiler representation produced at the internal GHC API
-- boundary. Metadata consumers stop at the checked environment.
data PipelineSelection result where
  PreparedStg :: PipelineSelection PreparedPipelineResult
  PreparedProducts :: Maybe FilePath -> PipelineSelection PreparedPipelineResult
  PreparedSegmentProducts :: TypedSegmentPlan -> Maybe FilePath -> PipelineSelection PreparedSegmentProductsResult
  WithTypedSegmentPreparation :: TypedSegmentPreparation -> PipelineSelection result -> PipelineSelection result
  CheckedEnvironment :: PipelineSelection CheckedEnvironmentResult
  CheckedPublicModule :: PipelineSelection CheckedPublicModuleResult
  CheckedEnvironmentProducts :: FilePath -> PipelineSelection CheckedEnvironmentResult
  WithCompilerExecution :: CompilerExecutionGrant -> CompilerExecutor -> PipelineSelection result -> PipelineSelection result
  WithPreparedModuleCompletion :: PreparedModuleCompletion -> PipelineSelection result -> PipelineSelection result
  WithCompilerDependencyExchange :: NativeDemandExchange -> PipelineSelection result -> PipelineSelection result

-- The Session owner emits and hydrates all captures as one private batch. The
-- returned actual globals replace earlier capture parameters before simplify.
type TypedSegmentPreparation = PackageRootSource -> ShippedSources -> HscEnv -> Map.Map (String,String) CanonicalInterfaceAdmission
  -> PendingTypedSegment -> IO (HscEnv, [(Id,Id)], [CapturedSessionInterface])

data PreparedSegmentProductsResult = PreparedSegmentProductsResult
  { preparedSegmentProducts :: PreparedPipelineResult
  , preparedSegmentCaptures :: TypedSegment
  }

-- | Acquired after finalization, before independent lowering starts. The
-- observer owns actual projection inputs captured by the request, including
-- retained generations. Projection consumes the lowering job's allowance;
-- demand incorporation runs serially on its coordinator.
type PreparedModuleCompletion = HscEnv -> Map.Map ModuleName ModIface -> Module
  -> Maybe ExactScope -> PreparedModuleCompletionInputs -> IO PreparedModuleObserver

-- | Immutable facts fixed before the native tasks start. A queued source
-- owner is distinct from a missing original; exact external executable groups
-- are already supplied. Siblings retain the full finalized typed Id census.
data PreparedModuleCompletionInputs = PreparedModuleCompletionInputs
  { completionRecovery :: Maybe RecoveryWorkspace
  , completionSourceOwners :: Set.Set Module
  , completionSiblings :: Map.Map String Id
  , completionNativeInputBasis :: StageNativeInputBasis
  , completionReuseContext :: ReuseContext
  , completionCanonicalInterfaces :: Map.Map (String,String) CanonicalInterfaceAdmission
  , completionAcquiredCanonicalOriginals :: Map.Map Module AdmittedFinalizedOriginal
  , completionJsonSourceOrigins :: Maybe JsonSourceOrigins
  , completionShippedSources :: !ShippedSources
  }

data PreparedModuleObserver = PreparedModuleObserver
  { observePreparedModule :: PreparedModule -> IO ()
    -- ^ Worker-safe immutable projection and short result publication only.
  , completedPreparedModule :: PreparedModule -> IO ()
    -- ^ Coordinator continuation; may schedule newly demanded work on the
    -- request's existing executor, without mutating the live Session.
  }

data PreparationKind = CheckOnly | PrepareStg

-- | Type-only compilation only needs a freshly built home interface while a
-- later source module in this same dependency-ordered pass imports it. The
-- checked target is returned directly to metadata consumers, so it is a leaf
-- unless another source module still has to typecheck against it.
data HomeInterfaceUse
  = HomeInterfaceLeaf
  | HomeInterfaceNeededBy ModuleName
  | HomeInterfaceNeededForSessionInjection

homeInterfaceUse :: ModSummary -> Map.Map ModuleName ModuleName -> HomeInterfaceUse
homeInterfaceUse summary laterConsumers
  | Just (SessionModule LibMod _) <- parseSessionModule
      (moduleNameString (ms_mod_name summary)) =
      HomeInterfaceNeededForSessionInjection
  | otherwise = maybe HomeInterfaceLeaf HomeInterfaceNeededBy
      (Map.lookup (ms_mod_name summary) laterConsumers)

-- | The consumer maps line up with summaries: each map records normal home
-- imports from only the modules after that position. Building them in one
-- reverse pass avoids rescanning every remaining suffix for every module.
homeInterfaceConsumers :: [ModSummary] -> [Map.Map ModuleName ModuleName]
homeInterfaceConsumers summaries = drop 1 (scanr addConsumer Map.empty summaries)
  where
    addConsumer summary laterConsumers
      | ms_hsc_src summary /= HsSrcFile = laterConsumers
      | otherwise = foldr addImport laterConsumers (ms_textual_imps summary)
      where
        addImport (_, imported) = Map.insertWith keepNearest (unLoc imported) (ms_mod_name summary)
        keepNearest new _ = new

-- | Prepared mode keeps the ordinary typed pipeline observations alongside
-- the unflattened per-module STG handoff.
-- Work facts are issued by the actual phase entry, independently of logging.
-- A passive preparation is an observation that incorrectly entered a checked
-- frontend phase; retaining this count makes the control-flow invariant testable.
data PhasePreparationWork = PhasePreparationWork
  { passiveCandidateObservations :: !Int
  , passiveCanonicalObservations :: !Int
  , checkedPhasePreparations :: !Int
  , makePhasePreparations :: !Int
  , passivePhasePreparations :: !Int
  } deriving (Eq, Show)

data PreparedPipelineResult = PreparedPipelineResult
  { ownedPprPipelineResult :: PipelineResult
  , ownedPprModules :: [PreparedModule]
  , ownedPprFrozenSiblings :: Map.Map String Id
  , ownedPprDeferredSources :: Map.Map Module DeferredSourceBody
  , ownedPprDependencies :: PreparedDependencies
  , ownedPprProductInterfaces :: Map.Map ModuleName ModIface
  , ownedPprFinalizedModules :: Map.Map ModuleName FinalizedModule
  , ownedPprPackageSource :: !PackageRootSource
  , ownedPprPackageImports :: Map.Map ModuleName PackageImportEvidence
  , ownedPprNativeInputBasis :: StageNativeInputBasis
  , ownedPprCandidateAdmissions :: [AdmittedSourceCandidate]
  , ownedPprReuseContext :: ReuseContext
  , ownedPprPhasePreparationWork :: PhasePreparationWork
  , ownedPprCanonicalOriginalInputs :: Maybe CanonicalOriginalInputs
  , ownedPprAcquiredCanonicalOriginals :: Map.Map Module AdmittedFinalizedOriginal
  }

-- Read accessors expose issued facts without record-update labels.
pprPipelineResult :: PreparedPipelineResult -> PipelineResult
pprPipelineResult = ownedPprPipelineResult

pprModules :: PreparedPipelineResult -> [PreparedModule]
pprModules = ownedPprModules

pprFrozenSiblings :: PreparedPipelineResult -> Map.Map String Id
pprFrozenSiblings = ownedPprFrozenSiblings

pprProductInterfaces :: PreparedPipelineResult -> Map.Map ModuleName ModIface
pprProductInterfaces = ownedPprProductInterfaces

pprFinalizedModules :: PreparedPipelineResult -> Map.Map ModuleName FinalizedModule
pprFinalizedModules = ownedPprFinalizedModules

-- Completion borrows only this sealed pipeline's successful phase. A caller
-- cannot associate another HPT allocation with its finalized interface.
pprCompletedModuleInterface :: PreparedPipelineResult -> ModuleName -> IO (Maybe CompletedModuleInterface)
pprCompletedModuleInterface prepared name = forM (Map.lookup name (pprFinalizedModules prepared)) $ \original -> do
  let environment = prHscEnv (pprPipelineResult prepared)
      owner = mi_module (hm_iface (finalizedHomeModInfo original))
      key = (unitString (moduleUnit owner),moduleNameString (moduleName owner))
  home <- maybe (throwIO (InterfaceHydratedHomeMissing key)) pure (lookupHpt (hsc_HPT environment) name)
  retainCompletedModuleInterface environment original home

preparedJsonSourceOrigins :: PreparedPipelineResult -> Maybe JsonSourceOrigins
preparedJsonSourceOrigins prepared = case ownedPprDependencies prepared of
  WorldScoped _ _ _ (Just (WorldPrivateCompletion _ _ _ _ origins _)) _ -> origins
  _ -> Nothing

pprCanonicalOriginalInputs :: PreparedPipelineResult -> Maybe CanonicalOriginalInputs
pprCanonicalOriginalInputs = ownedPprCanonicalOriginalInputs

pprAcquiredCanonicalOriginals :: PreparedPipelineResult -> Map.Map Module AdmittedFinalizedOriginal
pprAcquiredCanonicalOriginals = ownedPprAcquiredCanonicalOriginals

pprPackageSource :: PreparedPipelineResult -> PackageRootSource
pprPackageSource = ownedPprPackageSource

pprPackageImports :: PreparedPipelineResult -> Map.Map ModuleName PackageImportEvidence
pprPackageImports = ownedPprPackageImports

pprNativeInputBasis :: PreparedPipelineResult -> StageNativeInputBasis
pprNativeInputBasis = ownedPprNativeInputBasis

pprCandidateAdmissions :: PreparedPipelineResult -> [AdmittedSourceCandidate]
pprCandidateAdmissions = ownedPprCandidateAdmissions

pprOriginalBindings :: PreparedPipelineResult -> Map.Map Name SymbolIdentity
pprOriginalBindings = basisOriginalBindings . pprNativeInputBasis

pprOriginalReferences :: PreparedPipelineResult -> Map.Map SymbolIdentity WorldOriginalReference
pprOriginalReferences = basisWorldOriginalReferences . pprNativeInputBasis

pprPhasePreparationWork :: PreparedPipelineResult -> PhasePreparationWork
pprPhasePreparationWork = ownedPprPhasePreparationWork

pprReuseContext :: PreparedPipelineResult -> ReuseContext
pprReuseContext = ownedPprReuseContext

-- The opaque admissions retain the issuer's selected descriptor, loading
-- demand and captured owner as one value through every prepared consumer.
pprAcceptedCandidates :: PreparedPipelineResult -> [ModuleCandidate]
pprAcceptedCandidates = map admittedCandidateOriginal . ownedPprCandidateAdmissions

preparedCandidateOriginal :: AdmittedSourceCandidate -> ModuleCandidate
preparedCandidateOriginal = admittedCandidateOriginal

preparedCandidateProof :: AdmittedSourceCandidate -> CanonicalInterfaceProof
preparedCandidateProof = admittedCandidateProof

preparedCandidateRoots :: AdmittedSourceCandidate -> PackageImportEvidence
preparedCandidateRoots = admittedCandidateRoots

revalidatePreparedCandidateInputs :: PreparedPipelineResult -> IO ()
revalidatePreparedCandidateInputs prepared =
  revalidateAdmittedCandidateInputs (ownedPrHscEnv (ownedPprPipelineResult prepared)) (ownedPprCandidateAdmissions prepared)

-- | One publication owns both source lookup and retained exact imports.
-- Constructors stay private so consumers cannot pair unrelated compilations.
data PreparedDependencies
  = SourceOnly DependencyEvidence
  | ExactScoped DependencyEvidence ExactCompilation CompletedSourceImports
  | WorldScoped DependencyEvidence BS.ByteString BS.ByteString (Maybe WorldPrivateCompletion)
      WorldSourceCaptureBasis

-- The admitted producer and source-import projection belong to this completed
-- World operation. Earlier operations retain their own captured certificates.
data WorldSourceCaptureBasis = WorldSourceCaptureBasis String
  [((String,String,Bool),[(DependencyQualifier,String,Bool,String)])]

-- A read-only projection of the actual compiler route. Absence of a finite
-- scope cannot classify a held World completion as ordinary source.
data PreparedSourceRoute
  = PreparedOrdinarySource
  | PreparedExactSource ExactCompilation
  | PreparedWorldSource BS.ByteString BS.ByteString

-- One earlier completed source paired with the capture that authenticated
-- its exact compiler object and package facts. It is compiler availability;
-- the consuming worklist still prepares and certifies any native groups.
data WorldSourceOriginal = WorldSourceOriginal !FinalizedModule !LocalFinalizedAdmission

worldSourceOriginalFinalization :: WorldSourceOriginal -> FinalizedModule
worldSourceOriginalFinalization (WorldSourceOriginal original _) = original

worldSourceOriginalPackages :: WorldSourceOriginal -> PackageImportEvidence
worldSourceOriginalPackages (WorldSourceOriginal _ proof) = localFinalizedPackageEvidence proof

acquireWorldSourceOriginal :: PreparedPipelineResult -> Module -> LocalFinalizedAdmission
  -> IO (Maybe WorldSourceOriginal)
acquireWorldSourceOriginal prepared owner proof = case ownedPprDependencies prepared of
  WorldScoped _ _ domain (Just (WorldPrivateCompletion _ (WorldCompletedDependencies policy versions _) _ _ _ _)) _ -> do
    let WorldDependencyPolicy _ _ _ selectedDomain = policy
        (artifact,_,_) = localFinalizedInterface proof
        environment = prHscEnv (pprPipelineResult prepared)
    unless (selectedDomain == domain && (exactUnit artifact,exactModule artifact) ==
        (unitString (moduleUnit owner),moduleNameString (moduleName owner))) (throwIO WorldCellCorrupt)
    let match node = memoIssuer (completedModuleEntry node) == localCaptureIssuer proof
    node <- maybe (throwIO WorldCellCorrupt) pure $ do
      byIngress <- Map.lookup owner versions
      find match (concatMap Map.elems (Map.elems byIngress))
    let original = payloadFinalized (gmePayload (completedModuleEntry node))
        home = finalizedHomeModInfo original
    current <- maybe (throwIO WorldCellCorrupt) pure (lookupHpt (hsc_HPT environment) (moduleName owner))
    unless (mi_module (hm_iface home) == owner && sameWorldCellHome current home
        && mi_hsc_src (hm_iface home) == HsSrcFile && mi_hsc_src (hm_iface current) == HsSrcFile)
      (throwIO WorldCellCorrupt)
    pure (if isJust (localFinalizedCore proof)
      then Just (WorldSourceOriginal original proof) else Nothing)
  _ -> pure Nothing

-- Source capture shares the exact issuer with checked compilation. Required
-- interface seals come from the actual original-interface owner, never names
-- reconstructed as source/native authority.
capturePreparedSourceOriginals :: FileOffer -> OriginalInterfaceArtifacts -> PreparedPipelineResult
  -> (String,String) -> FinalizedModuleArtifacts -> DependencyEvidence
  -> IO (Map.Map (String,String) CanonicalInterfaceProof,[(FilePath,DeliveredArtifact)])
capturePreparedSourceOriginals fileOffer originals prepared target finalized evidence = case ownedPprDependencies prepared of
  WorldScoped _ _ _ _ (WorldSourceCaptureBasis producer imports) ->
    capture producer (map interfaceRow (Map.elems (prCanonicalInterfaceAdmissions (pprPipelineResult prepared)))) imports
  ExactScoped _ compilation _ ->
    let scope = compilationScope compilation
    in capture (scopeProducerSha256 scope) (scopeInterfaces scope) (compilationExactImports compilation)
  _ -> pure (Map.empty,[])
  where
    capture producer inherited imports = do
      let requirements = Map.unions (map localFinalizedRequirements (Map.elems (finalizedLocalAdmissions finalized)))
      requiredSeals <- fmap Map.fromList $ forM (Map.toAscList requirements) $ \(key@(unit,name),expected) -> do
        actual <- originalInterfaceSha256 originals (mkModule (stringToUnit unit) (mkModuleName name))
          >>= maybe (throwIO WorldCellCorrupt) pure
        unless (actual == expected) (throwIO WorldCellCorrupt)
        pure (key,actual)
      let ownSeals = Map.fromList [((Text.unpack unit,Text.unpack name),Text.unpack sha)
            | ((unit,name),sha) <- finalizedInterfaceSeals finalized]
      captureSourceOriginals fileOffer producer inherited [] (Map.union requiredSeals ownSeals)
        imports target finalized evidence
    interfaceRow (ModuleInterfaceAdmission proof) = canonicalInterfaceInput proof
    interfaceRow (LocalInterfaceAdmission proof) = localFinalizedInterface proof

preparedSourceRoute :: PreparedPipelineResult -> PreparedSourceRoute
preparedSourceRoute prepared = case ownedPprDependencies prepared of
  SourceOnly _ -> PreparedOrdinarySource
  ExactScoped _ exact _ -> PreparedExactSource exact
  WorldScoped _ base domain _ _ -> PreparedWorldSource base domain

-- Only the completed compiler pass captures which original authored requests
-- actually resolved to fresh home roots. Generated imports cannot issue one.
newtype CompletedSourceImports = CompletedSourceImports [(ImportIntent,(String,String))]

preparedDependencies
  :: PipelineVariant -> DependencyEvidence -> Maybe ExactCompilation -> IO PreparedDependencies
preparedDependencies variant fresh exact
  | Just (WorldSourceInputBasis {wsibFacts=facts,wsibReceipt=receipt}) <- pvWorldSources variant = case exact of
      Nothing -> do
        selected <- readIORef receipt
        imports <- case selected of
          Just (WorldSourceSelection _ imports _ _ _,_) -> pure imports
          Nothing -> throwIO WorldCellCorrupt
        let producer = hexBytes (worldInputsProducer facts)
        _ <- evaluate (length producer)
        pure (WorldScoped fresh (worldInputsIdentityBytes facts)
          (worldSourceDomainSha256 (worldInputsSources facts)) (pvWorldCompletedDependencies variant)
          (WorldSourceCaptureBasis producer imports))
      Just _ -> throwIO CheckedPurposeMismatch
preparedDependencies _ fresh Nothing = pure (SourceOnly fresh)
preparedDependencies _ fresh (Just exact@(ExactCompilation
    (CompletedFiniteImportAdmission _ _ _ requests _) _)) = do
  let roots = [(intent,key) | (intent,qualifier,key) <- requests
        , [node] <- [[node | node <- dependencyModules fresh
            , (dependencyModuleUnit node,dependencyModuleName node) == key
            , not (dependencyModuleBoot node)]]
        , AuthoredSourceImport owner _ <- [intent]
        , any (\selection -> dependencyResolutionQualifier selection == qualifier
            && dependencyResolutionModule selection == moduleNameString owner
            && not (dependencyResolutionBoot selection)
            && dependencyResolutionSelected selection == Just (dependencyModuleSource node))
            (dependencyResolutions fresh)]
  pure (ExactScoped fresh exact (CompletedSourceImports (nub roots)))

-- | Fresh source lookup only; retained exact imports are deliberately absent.
preparedFreshDependencies :: PreparedPipelineResult -> DependencyEvidence
preparedFreshDependencies prepared = case ownedPprDependencies prepared of
  SourceOnly fresh -> fresh
  ExactScoped fresh _ _ -> fresh
  WorldScoped fresh _ _ _ _ -> fresh

-- | Exact-scope evidence only; fresh source imports remain in their own view.
preparedExactCompilation :: PreparedPipelineResult -> Maybe ExactCompilation
preparedExactCompilation prepared = case preparedSourceRoute prepared of
  PreparedExactSource exact -> Just exact
  _ -> Nothing

-- | Complete direct home imports of a fresh original, combining selected source
-- owners with retained exact owners. Fresh SOURCE imports resolve through their
-- boot witnesses; exact SOURCE imports are refused before pipeline publication.
-- Package imports confer no home requirement. The lexical row is one canonical
-- set, independent of its fresh/retained partition or authored import order.
preparedHomeRequirements :: PreparedPipelineResult -> String -> String -> Either String [(String, String)]
preparedHomeRequirements prepared unit owner = do
  fresh <- selectedFreshHomeRequirements (preparedFreshDependencies prepared) unit owner
  let exact = [(importedUnit,name)
        | compilation <- maybe [] pure (preparedExactCompilation prepared)
        , ((sourceUnit,sourceName,False), edges) <- compilationExactImports compilation
        , sourceUnit == unit, sourceName == owner
        , (_,name,_,importedUnit) <- edges]
  pure (Set.toAscList (Set.fromList (fresh ++ exact)))

-- | Metadata has no executable projection. The environment
-- retains dependency interfaces and the target's exact checked reader scope.
data CheckedEnvironmentResult = CheckedEnvironmentResult
  { crHscEnv :: HscEnv
  , crTargetTcGblEnv :: TcGblEnv
  , crTargetRdrEnv :: GlobalRdrEnv
  , crInspectionProbes :: Map.Map String Id
  , crResultType :: Maybe Type
  , crCheckedBinderPins :: [CheckedBinderPin]
  , crWarnings :: [Diag]
  }

-- Issued only by successful checking of the actual demanded module. No mutable
-- target typechecker environment or executable target survives this projection.
data CheckedPublicModuleResult = CheckedPublicModuleResult
  HomeModInfo HomePackageTable DependencyEvidence [Diag]

checkedPublicModuleIdentity :: CheckedPublicModuleResult -> Module
checkedPublicModuleIdentity (CheckedPublicModuleResult home _ _ _) = mi_module (hm_iface home)

checkedPublicModuleEvidence :: CheckedPublicModuleResult -> DependencyEvidence
checkedPublicModuleEvidence (CheckedPublicModuleResult _ _ evidence _) = evidence

data WorldModulePolicy = WorldLiterateSource | WorldPreprocessing
  | WorldUntrackedOptions | WorldCodeGeneration | WorldSideOutputs | WorldOutputPolicyChanged
  | WorldSearchInputsChanged | WorldUncapturedDependency | WorldPrivateModule
  deriving (Eq, Show)

data WorldModulePolicyFailure = WorldModulePolicyFailure FilePath WorldModulePolicy
  deriving (Show)

instance Exception WorldModulePolicyFailure

selectionKind :: PipelineSelection result -> PreparationKind
selectionKind PreparedStg = PrepareStg
selectionKind (PreparedProducts _) = PrepareStg
selectionKind (PreparedSegmentProducts _ _) = PrepareStg
selectionKind (WithTypedSegmentPreparation _ inner) = selectionKind inner
selectionKind CheckedEnvironment = CheckOnly
selectionKind CheckedPublicModule = CheckOnly
selectionKind (CheckedEnvironmentProducts _) = CheckOnly
selectionKind (WithCompilerExecution _ _ selection) = selectionKind selection
selectionKind (WithPreparedModuleCompletion _ selection) = selectionKind selection
selectionKind (WithCompilerDependencyExchange _ selection) = selectionKind selection

capturesProductInterfaces :: PipelineSelection result -> Bool
capturesProductInterfaces (PreparedProducts _) = True
capturesProductInterfaces (PreparedSegmentProducts _ _) = True
capturesProductInterfaces (WithTypedSegmentPreparation _ inner) = capturesProductInterfaces inner
capturesProductInterfaces (WithCompilerExecution _ _ selection) = capturesProductInterfaces selection
capturesProductInterfaces (WithPreparedModuleCompletion _ selection) = capturesProductInterfaces selection
capturesProductInterfaces (WithCompilerDependencyExchange _ selection) = capturesProductInterfaces selection
capturesProductInterfaces _ = False

checksPublicModule :: PipelineSelection result -> Bool
checksPublicModule CheckedPublicModule = True
checksPublicModule (WithCompilerExecution _ _ inner) = checksPublicModule inner
checksPublicModule (WithPreparedModuleCompletion _ inner) = checksPublicModule inner
checksPublicModule (WithCompilerDependencyExchange _ inner) = checksPublicModule inner
checksPublicModule (WithTypedSegmentPreparation _ inner) = checksPublicModule inner
checksPublicModule _ = False

dependencyExchangeFor :: PipelineSelection result -> Maybe NativeDemandExchange
dependencyExchangeFor (WithCompilerDependencyExchange exchange _) = Just exchange
dependencyExchangeFor (WithPreparedModuleCompletion _ inner) = dependencyExchangeFor inner
dependencyExchangeFor (WithTypedSegmentPreparation _ inner) = dependencyExchangeFor inner
dependencyExchangeFor (WithCompilerExecution _ _ inner) = dependencyExchangeFor inner
dependencyExchangeFor _ = Nothing

data PipelineResult = PipelineResult
  { ownedPrBindingFacts :: !BindingFacts
  , ownedPrHscEnv :: HscEnv
  , ownedPrShippedSources :: !ShippedSources
  -- | Actual thin-interface bytes selected by session injection.
  -- These authorize type-dependency seals, not source or native products.
  , ownedPrInjectedSessionInterfaces :: [CapturedSessionInterface]
  -- | New typed capture outputs, kept distinct from injected inputs.
  , ownedPrProducedSessionInterfaces :: [CapturedSessionInterface]
  -- | Verified canonical owners selected by this exact compiler request.
  -- Retained home interfaces have no source location in the GHC finder.
  , ownedPrCanonicalInterfaceAdmissions :: Map.Map (String,String) CanonicalInterfaceAdmission
  -- | The GHC-inferred type of the target module's @__user@ binding (the eval's
  -- top-level expression), rendered to a string via 'ppr'. 'Nothing' when no
  -- @__user@ binding is present (e.g. fixture/Suite extraction). Captured at the
  -- typecheck stage because our CBOR serializer strips all type information.
  --
  -- This display string is not parser-faithful: 'ppr' can elide qualifiers or
  -- use Unicode. Cross-turn typechecking must use structured type data.
  , ownedPrCapturedType :: Maybe String
  -- | Post-zonk types of compiler-reserved local aliases emitted by the cell
  -- checker. These are structured separately from display-only inspection
  -- strings because the runtime replants them into staged statement compiles.
  , ownedPrCheckedBinderPins :: [CheckedBinderPin]
  -- | The GHC 'Type' of the target module's @result@ binding, captured for the
  -- value-binding mode. For @result = do { x <- action;
  -- pure x } :: Eff stack T@ this is the FULL @Eff stack T@; 'stripMonadHead'
  -- recovers the bound value type @T@. 'Nothing' when the module has no @result@
  -- binder (every non-bind extraction — reference turns, fixtures, one-shot
  -- evals — so the field is inert off the bind path).
  , ownedPrResultType :: Maybe Type
  -- | GHC diagnostic warnings (@-Wincomplete-patterns@, name shadowing, ...)
  -- emitted while compiling the TARGET module — dependency modules (the
  -- preamble, stdlib) are excluded, see 'diagnosticCollectorHook'. Rendered by
  -- GHC's own diagnostic pretty-printer. The rendered and structured views
  -- retain the same captured warning; neither is reconstructed from the other.
  -- Empty on a clean compile.
  , ownedPrWarnings :: [(String, Diag)]
  -- | GHC's resolved reader environment for the target module. Inspection
  -- uses this exact scope rather than reconstructing visibility from source.
  , ownedPrTargetRdrEnv :: GlobalRdrEnv
  , ownedPrTargetTcGblEnv :: TcGblEnv
  , ownedPrPrivateDriverInstanceOwners :: !(Maybe ([Module], [Module]))
  }

-- Read accessors expose issued facts without record-update labels.
prBindingFacts :: PipelineResult -> BindingFacts
prBindingFacts = ownedPrBindingFacts

prHscEnv :: PipelineResult -> HscEnv
prHscEnv = ownedPrHscEnv

prShippedSources :: PipelineResult -> ShippedSources
prShippedSources = ownedPrShippedSources

prInjectedSessionInterfaces :: PipelineResult -> [CapturedSessionInterface]
prInjectedSessionInterfaces = ownedPrInjectedSessionInterfaces

prProducedSessionInterfaces :: PipelineResult -> [CapturedSessionInterface]
prProducedSessionInterfaces = ownedPrProducedSessionInterfaces

prCanonicalInterfaceAdmissions :: PipelineResult -> Map.Map (String,String) CanonicalInterfaceAdmission
prCanonicalInterfaceAdmissions = ownedPrCanonicalInterfaceAdmissions

prCapturedType :: PipelineResult -> Maybe String
prCapturedType = ownedPrCapturedType

prCheckedBinderPins :: PipelineResult -> [CheckedBinderPin]
prCheckedBinderPins = ownedPrCheckedBinderPins

prResultType :: PipelineResult -> Maybe Type
prResultType = ownedPrResultType

prWarnings :: PipelineResult -> [String]
prWarnings = map fst . ownedPrWarnings

prWarningDiagnostics :: PipelineResult -> [Diag]
prWarningDiagnostics = map snd . ownedPrWarnings

prTargetRdrEnv :: PipelineResult -> GlobalRdrEnv
prTargetRdrEnv = ownedPrTargetRdrEnv

prTargetTcGblEnv :: PipelineResult -> TcGblEnv
prTargetTcGblEnv = ownedPrTargetTcGblEnv

prPrivateDriverInstanceOwners :: PipelineResult -> Maybe ([Module], [Module])
prPrivateDriverInstanceOwners = ownedPrPrivateDriverInstanceOwners


checkCellInstances
  :: (CellSourcePlan -> IO result)
  -> CellSourcePlan
  -> IO (CellSourcePlan, result)
checkCellInstances compile plan = do
  attempted <- try (compile plan)
  case attempted of
    Right result -> pure (plan, result)
    Left (GeneratedInstanceRejection failure rejected) -> do
      let remaining = retryCellInstancePlan rejected plan
      if remaining == plan
        then throwIO failure
        else checkCellInstances compile remaining

-- | Capture native expression types and effect lifting without probing display
-- instances. Output is an explicit authored effect.
cellExpressionPlans :: CheckedEnvironmentResult -> IO [CellExpressionPlan]
cellExpressionPlans result = map fst <$> cellExpressionEvidence result

cellExpressionEvidence :: CheckedEnvironmentResult -> IO [(CellExpressionPlan, CheckedSignature)]
cellExpressionEvidence result = forM expressionIds $ \identifier -> do
  effectConstructor <- maybe
    (fail "effect-row helper type was not captured") pure
    (capturedEffectConstructor environment)
  uniqueSupply <- mkSplitUniqSupply 'z'
  stableType <- maybe (fail "expression evidence contains a dependently-kinded unresolved type") pure
    (stabilizeCellEvidenceType uniqueSupply (stabilizeEffectRows (idType identifier)))
  when (zonkAnyTyCon `elementOfUniqSet` tyConsOfType stableType) $
    fail "expression evidence still contains an unresolved internal type"
  let occurrence = occNameString (nameOccName (idName identifier))
      (_, _, outerBody) = tcSplitSigmaTy stableType
      liftPlan = case effectResultType effectConstructor outerBody of
        Just _ -> ExpressionEffectful
        Nothing -> ExpressionPure
  let plan = CellExpressionPlan
        { expressionPlanKey = occurrence
        , expressionPlanLift = liftPlan
        , expressionPlanType = renderCellPinType names stableType
        , expressionPlanHeads = nominalHeadsOfType stableType
        }
  signature <- captureCheckedSignature (crHscEnv result) occurrence stableType
  pure (plan, signature)
  where
    environment = crTargetTcGblEnv result
    names = mkNamePprCtx (PromTickCtx True True)
      (hsc_unit_env (crHscEnv result)) (tcg_rdr_env environment)
    expressionIds = Map.elems $ Map.fromList
      [ (occurrence, identifier)
      | identifier <- collectDataIds (tcg_binds environment)
      , let occurrence = occNameString (nameOccName (idName identifier))
      , "__tidepool_cell_expr_" `isPrefixOf` occurrence
      ]

-- The pure preview argument carries the original native input type.
activationPreviewInputType :: TcGblEnv -> Either String Type
activationPreviewInputType environment = do
  preview <- unique "__activationPreview"
  case splitFunTys preview of
    ([Scaled _ input], _) -> Right input
    _ -> Left "activation preview has no single monomorphic input argument"
  where
    unique name = case [idType identifier | identifier <- typeEnvIds (tcg_type_env environment)
      , occNameString (nameOccName (idName identifier)) == name] of
      [ty] -> Right ty
      _ -> Left ("activation preview has no unique checked binder: " ++ name)

cellCheckedBinderSignatures :: CheckedEnvironmentResult -> IO [CheckedSignature]
cellCheckedBinderSignatures result = forM identifiers $ \identifier -> do
  supply <- mkSplitUniqSupply 'z'
  stable <- maybe (fail "checked binder has a dependently-kinded unresolved type") pure
    (stabilizeCellEvidenceType supply (stabilizeEffectRows (idType identifier)))
  when (zonkAnyTyCon `elementOfUniqSet` tyConsOfType stable) $
    fail "checked binder still contains an unresolved internal type"
  captureCheckedSignature (crHscEnv result)
    (occNameString (nameOccName (idName identifier))) stable
  where
    identifiers = Map.elems $ Map.fromList
      [(occNameString (nameOccName (idName identifier)), identifier)
      | identifier <- collectDataIds (tcg_binds (crTargetTcGblEnv result))
      , "__tidepool_cell_pin_" `isPrefixOf` occNameString (nameOccName (idName identifier))]

-- | Solve the class predicate carried by a reserved generated helper after
-- replacing its final type argument with the checked value type. This keeps
-- multi-parameter context such as the exact effect row and uses the resolved
-- class Name rather than source spelling.
satisfiesCapturedConstraint :: HscEnv -> TcGblEnv -> String -> Type -> IO Bool
satisfiesCapturedConstraint hsc environment helper valueType = do
  (constraintClass, constraintArguments) <-
    maybe (fail ("constraint helper was not captured: " ++ helper)) pure captured
  let (_, predicates, body) = tcSplitSigmaTy valueType
  (_, checked) <- initTcWithGbl hsc environment
    (mkRealSrcSpan (mkRealSrcLoc (mkFastString "<display constraint>") 1 1)
      (mkRealSrcLoc (mkFastString "<display constraint>") 1 1)) $ do
      givens <- newEvVars predicates
      inert <- tcCheckGivens emptyInert (listToBag givens)
      case inert of
        Nothing -> pure False
        Just solved -> tcCheckWanteds solved
          [mkClassPred constraintClass (replaceLast constraintArguments body)]
  maybe (fail "captured constraint solver failed") pure checked
  where
    captured = case capturedBindingType helper environment of
      Just helperType -> case tcSplitSigmaTy helperType of
        (_, predicate : _, _) -> getClassPredTys_maybe predicate
        _ -> Nothing
      Nothing -> Nothing
    replaceLast [] _ = []
    replaceLast arguments replacement = init arguments ++ [replacement]

capturedEffectConstructor :: TcGblEnv -> Maybe TyCon
capturedEffectConstructor environment = do
  helperType <- capturedBindingType "__tidepoolInEffectRow" environment
  let (_, _, body) = tcSplitSigmaTy helperType
  (_, _, argument, _) <- splitFunTy_maybe body
  fst <$> splitTyConApp_maybe argument

effectResultType :: TyCon -> Type -> Maybe Type
effectResultType expected ty = do
  (constructor, arguments) <- splitTyConApp_maybe ty
  if tyConUnique constructor == tyConUnique expected
    then case reverse arguments of
      resultType : _ -> Just resultType
      [] -> Nothing
    else Nothing

-- GHC closes unconstrained metavariables in a checked expression with its
-- internal, unexported @ZonkAny@ type. Re-generalize equal placeholders into
-- the same quantified variable before serializing the type into a later
-- source module. This preserves parametric expressions such as @pure id@
-- without exposing an internal type constructor or choosing an arbitrary
-- concrete instantiation.
stabilizeCellEvidenceType :: UniqSupply -> Type -> Maybe Type
stabilizeCellEvidenceType supply ty
  | all hasNoOriginalKindVariables zonkTypes = Just $
      mkInvisForAllTys (map (mkTyVarBinder SpecifiedSpec) sortedVariables) (go ty)
  | otherwise = Nothing
  where
    hasNoOriginalKindVariables zonk = isEmptyVarSet (tyCoVarsOfType kind)
      where kind = typeKind zonk
    zonkTypes = nubBy eqType (collect ty)
    variables = zipWith3 variable [0 :: Int ..] uniques zonkTypes
    sortedVariables = scopedSort variables
    variable index unique zonk = mkTyVar
      (mkInternalName unique
        (mkTyVarOcc ("cell" ++ show index)) noSrcSpan)
      (go (typeKind zonk))
    uniques = let (unique, rest) = takeUniqFromSupply supply
              in unique : uniquesFrom rest
    uniquesFrom current = let (unique, rest) = takeUniqFromSupply current
                          in unique : uniquesFrom rest
    replacements = zip zonkTypes variables
    go zonk@(TyConApp tc _)
      | tc == zonkAnyTyCon
      , Just (_, replacement) <- find (eqType zonk . fst) replacements
      = mkTyVarTy replacement
    go (TyConApp tc args) = TyConApp tc (map go args)
    go (AppTy f x) = AppTy (go f) (go x)
    go (ForAllTy binder body) = ForAllTy binder (go body)
    go (FunTy flag mult arg result) =
      FunTy flag (go mult) (go arg) (go result)
    go (CastTy inner coercion) = CastTy (go inner) coercion
    go other = other
    collect zonk@(TyConApp tc args)
      | tc == zonkAnyTyCon = zonk : concatMap collect args
      | otherwise = concatMap collect args
    collect (AppTy f x) = collect f ++ collect x
    collect (ForAllTy _ body) = collect body
    collect (FunTy _ mult arg result) =
      collect mult ++ collect arg ++ collect result
    collect (CastTy inner _) = collect inner
    collect _ = []

-- The retry recipe names generated candidates; GHC supplies their exact
-- target and class identities before the target's typecheck can fail.
data GeneratedInstanceRecipe = GeneratedInstanceRecipe
  { generatedDisplayAlias :: String
  , generatedGenericTargets :: [String]
  , generatedStructuralTargets :: [String]
  } deriving (Eq, Show)

cellGeneratedInstanceRecipe :: CellSourcePlan -> GeneratedInstanceRecipe
cellGeneratedInstanceRecipe plan = GeneratedInstanceRecipe
  { generatedDisplayAlias = cellPlanStructuralDisplayAlias plan
  , generatedGenericTargets = map genericDeclarationTarget (cellPlanGenericDeclarations plan)
  , generatedStructuralTargets = map structuralDisplayTargetName (cellPlanStructuralDisplayTargets plan)
  }

data GeneratedInstanceRejection = GeneratedInstanceRejection SourceError [GeneratedInstanceFailure]

instance Show GeneratedInstanceRejection where
  show (GeneratedInstanceRejection _ failures) = "generated instance rejection: " ++ show failures

instance Exception GeneratedInstanceRejection

data GeneratedInstanceAuthority = GeneratedInstanceAuthority
  { generatedTargetModule :: Module
  , generatedDisplayName :: Maybe Name
  }

-- Capture only from the actual generated import under this admitted compiler
-- environment. Export Names preserve the defining unit through reexports.
withGeneratedInstanceRecovery
  :: GeneratedInstanceRecipe -> HscEnv -> ModSummary -> ParsedModule -> IO a -> IO a
withGeneratedInstanceRecovery recipe environment summary parsed action = do
  displayName <- if null (generatedStructuralTargets recipe)
    then pure Nothing
    else Just <$> captureDisplayName
  let authority = GeneratedInstanceAuthority (ms_mod summary) displayName
  action `catch` \failure -> case rejectedCellInstances recipe authority failure of
    [] -> throwIO failure
    rejected -> throwIO (GeneratedInstanceRejection failure rejected)
  where
    captureDisplayName = do
      declaration <- case
          [decl | L _ decl <- hsmodImports (unLoc (pm_parsed_source parsed))
          , fmap unLoc (ideclAs decl) == Just (mkModuleName (generatedDisplayAlias recipe))] of
        [found] -> pure found
        _ -> fail "generated Display companion has no unique compiler import"
      let importedName = unLoc (ideclName declaration)
          qualifier = renameRawPkgQual (hsc_unit_env environment) importedName (ideclPkgQual declaration)
      resolved <- findImportedModule environment importedName qualifier
      owner <- case resolved of
        Found _ found -> pure found
        _ -> fail "generated Display companion import cannot be resolved"
      loaded <- initIfaceCheck (ppr importedName) environment $
        loadInterface (ppr importedName) owner (ImportByUser (ideclSource declaration))
      iface <- case loaded of
        MaybeErr.Succeeded found | mi_module found == owner -> pure found
        _ -> fail "generated Display companion import has no admitted interface"
      exports <- either fail pure (selectedImportNames (mi_exports iface) (ideclImportList declaration))
      case nub [name | name <- exports, isTcOcc (nameOccName name)
                    , occNameString (nameOccName name) == "Display"] of
        [name] -> pure name
        _ -> fail "generated Display companion import has no unique Display export"

rejectedCellInstances
  :: GeneratedInstanceRecipe -> GeneratedInstanceAuthority -> SourceError -> [GeneratedInstanceFailure]
rejectedCellInstances recipe authority failure = nub
  [ rejection occurrence
  | envelope <- toList (getMessages (srcErrorMessages failure))
  , GhcTcRnMessage diagnostic <- [errMsgDiagnostic envelope]
  , (rejection, candidates, ty) <- rejectedTypes diagnostic
  , Just (constructor, _) <- [splitTyConApp_maybe ty]
  , nameModule_maybe (tyConName constructor) == Just (generatedTargetModule authority)
  , let occurrence = occNameString (nameOccName (tyConName constructor))
  , occurrence `elem` candidates
  ]
  where
    generic = generatedGenericTargets recipe
    structural = generatedStructuralTargets recipe
    rejectedTypes (TcRnMessageWithInfo _ (TcRnMessageDetailed _ message)) = rejectedTypes message
    rejectedTypes (TcRnWithHsDocContext _ message) = rejectedTypes message
    rejectedTypes (TcRnCannotDeriveInstance cls types _ _ (DerivErrGenerics _))
      | nameUnique (className cls) == genClassKey = [(UnsupportedGeneric, generic, ty) | ty <- types]
    rejectedTypes (TcRnDupInstanceDecls _ instances) =
      [ (rejection, candidates, ty)
      | instance' <- toList instances
      , (rejection, candidates) <-
          if nameUnique (className (is_cls instance')) == genClassKey
            then [(GenericDuplicate, generic)]
            else [(StructuralDisplayCompanionDuplicate, structural)
                 | Just (className (is_cls instance')) == generatedDisplayName authority]
      , ty <- is_tys instance' ]
    -- A derived consumer can demand Generic before duplicate-instance
    -- validation runs. Use the solver's actual matching instances, with the
    -- same class/target identity checks as declaration-time recovery.
    rejectedTypes (TcRnSolverReport (SolverReportWithCtxt
      { reportContent = TcError.OverlappingInstances { TcError.overlappingInstances_matches = instances } }) _)
      | let matches = [instance' | instance' <- toList instances
              , nameUnique (className (is_cls instance')) == genClassKey]
      , length matches >= 2 =
          [(GenericDuplicate, generic, ty) | instance' <- matches, ty <- is_tys instance']
    rejectedTypes (TcRnConflictingFamInstDecls instances) =
      [(GenericDuplicate, generic, ty) | instance' <- toList instances
      , nameUnique (fi_fam instance') == repTyConKey, ty <- fi_tys instance']
    rejectedTypes _ = []

-- A public World target must already belong to the admitted namespace.
-- Failure to find its label cannot turn it into a physical file request.
capturedImportRoot :: PipelineVariant -> FilePath -> IO (Maybe WS.WorldSource)
capturedImportRoot variant path = case (pvImportCapture variant,pvWorldNamespace variant) of
  (OrdinaryRootImports,Just headers) ->
    case WS.lookupSource (worldNamespace headers) path of
      Just source | captured && WS.sourceLabel source == path -> pure (Just source)
      _ -> throwIO WorldQueryCorrupt
  _ | captured -> throwIO WorldCellCorrupt
    | otherwise -> pure Nothing
  where captured = capturedSource variant path

-- | Select the target identity issued by the source downsweep. Source paths
-- distinguish the requested module from its dependencies; header spelling,
-- CPP and the implicit Main owner remain GHC's decisions.
targetModuleFor :: PipelineVariant -> ModuleGraph -> FilePath -> IO Module
targetModuleFor variant graph path = do
  captured <- capturedImportRoot variant path
  requested <- maybe (canonicalizePath path) (pure . WS.sourceLabel) captured
  matches <- filterM (\summary -> case ml_hs_file (ms_location summary) of
    Nothing -> pure False
    Just source
      | isJust captured || capturedSource variant source -> pure (path == source)
      | otherwise -> (== requested) <$> canonicalizePath source)
    [summary | ModuleNode _ summary <- mgModSummaries' graph
      , ms_hsc_src summary == HsSrcFile]
  case matches of
    [summary] -> pure (ms_mod summary)
    _ -> fail "source downsweep target summary is missing or duplicated"

runPipelineSelected :: PipelineSelection result -> FilePath -> [FilePath] -> IO result
runPipelineSelected selection path includes =
  runPipelineSessionSelected selection Set.empty GeneralCompile Nothing path includes Nothing

-- Retained-generation policy enters the same scoped kernel as ordinary
-- finite and daemon requests. This wrapper returns facts, not a live allowance.
runPipelineSelectedRetaining
  :: PipelineSelection result -> Set.Set SymbolIdentity -> FilePath -> [FilePath] -> IO result
runPipelineSelectedRetaining selection retained path includes =
  runPipelineSessionSelected selection retained GeneralCompile Nothing path includes Nothing

-- The process owner supplies this configuration before any authored compiler
-- effect runs. A resident compiler retains it across requests and recovery;
-- candidates and mutable source code cannot replace their own authority.
newtype CompilerProducerIdentity = CompilerProducerIdentity BS.ByteString
  deriving (Eq, Show)

data NativeProductProvenance = NativeProductProvenance !BS.ByteString !BS.ByteString

nativeProductProducer :: NativeProductProvenance -> BS.ByteString
nativeProductProducer (NativeProductProvenance producer _) = producer

nativeProductProfile :: NativeProductProvenance -> BS.ByteString
nativeProductProfile (NativeProductProvenance _ profile) = profile

data NativeProductConfigurationUnavailable = NativeProductConfigurationUnavailable
  deriving Show
instance Exception NativeProductConfigurationUnavailable

captureCompilerProducerIdentity :: IO (Maybe CompilerProducerIdentity)
captureCompilerProducerIdentity = lookupEnv "TIDEPOOL_COMPILER_PRODUCER" >>= traverse decode
  where
    decode raw
      | length raw /= 64 || any (`notElem` ("0123456789abcdef" :: String)) raw
          || all (== '0') raw = fail "invalid compiler launch producer identity"
      | otherwise = pure (CompilerProducerIdentity (SHA256.hash (BS.pack (pairs raw))))
    pairs [] = []
    pairs (first:second:remaining) =
      fromIntegral (16 * digitToInt first + digitToInt second) : pairs remaining
    pairs _ = error "validated compiler producer has odd length"

-- ---------------------------------------------------------------------------
-- The shared compile loop and its two seams
--
-- 'runCompileCycle' owns load-time finalization, dependency-ordered deferred
-- finalization, demand-driven STG preparation and the result merge. Normal and
-- session compilation supply their admission and injection seams through one
-- 'PipelineVariant'.
-- ---------------------------------------------------------------------------

-- | Which finalized modules proceed to prepared STG.
data TierPolicy
  = OptimizeEveryModule
    -- ^ Prepare each module in dependency order.
  | OptimizeCoreReachable
    -- ^ Finalize every source owner in dependency order, then prepare only
    -- the target's desugared Core reference closure.

-- | A pipeline variant: everything the shared skeleton cannot decide for
-- itself. 'pvPlan' runs after @depanal@ (it needs the downsweep graph) and
-- before @load'@.
data ImportCaptureRoute = OrdinaryRootImports | GeneratedRootImports GeneratedScaffoldRecipe

-- Ordinary source is an explicit entry contract. Generated-only purposes may
-- never downgrade a missing recipe to an all-authored import census.
importCaptureRoute :: CompilePurpose -> IO ImportCaptureRoute
importCaptureRoute purpose = case generatedRecipe purpose of
  Just recipe -> pure (GeneratedRootImports recipe)
  Nothing | ordinaryLeaf purpose -> pure OrdinaryRootImports
  Nothing -> fail "generated compile purpose lacks its captured import recipe"
  where
    ordinaryLeaf (ExactScopeCompile inner _) = ordinaryLeaf inner
    ordinaryLeaf (GeneratedInstanceCheck _ inner) = ordinaryLeaf inner
    ordinaryLeaf GeneralCompile = True
    ordinaryLeaf InspectionTypeCompile = True
    ordinaryLeaf CertifyHomeProductsCompile = True
    ordinaryLeaf OriginalDeclarationCompile = True
    ordinaryLeaf _ = False

pvGeneratedScaffold :: PipelineVariant -> Maybe GeneratedScaffoldRecipe
pvGeneratedScaffold variant = case pvImportCapture variant of
  OrdinaryRootImports -> Nothing
  GeneratedRootImports recipe -> Just recipe

-- Fresh SOURCE observations precede any interface-backed Finder entries.
-- Constructors stay with the adapters that own actual GHC/source admission.
data SourceInputs = DiskInputs | HeldInputs !WS.WorldSources !(Maybe CapturedGeneratedScaffoldSource)

-- Only disk-backed inputs require a second observation before publication.
mutableSources :: SourceInputs -> [DependencySource] -> [DependencySource]
mutableSources DiskInputs = id
mutableSources (HeldInputs _ (Just generated))
  | isNothing (capturedResidentBody generated) =
      filter ((== capturedGeneratedScaffoldPath generated) . dependencySourcePath)
mutableSources HeldInputs{} = const []

data SourceGraphObservation = SourceGraphObservation ModuleGraph DependencyEvidence [DependencySource]

data InterfaceInstallationFailure
  = InterfaceSourceObservationIncomplete
  | InterfaceSourceObservationChanged
  | InterfacePhaseSourceChanged (String,String)
  | InterfaceCapturedSelectionFailure String
  deriving Show
instance Exception InterfaceInstallationFailure

observeSourceGraph :: SourceInputs -> HscEnv -> ModuleGraph -> IO SourceGraphObservation
observeSourceGraph inputs environment graph = do
  captured <- captureDependencySources inputs graph
  unless (snd captured) (throwIO InterfaceSourceObservationIncomplete)
  evidence <- dependencyEvidenceFor inputs environment captured graph []
  pure (SourceGraphObservation graph evidence (mutableSources inputs (dependencySources evidence)))

requireSourceObservation :: SourceGraphObservation -> ModuleGraph -> IO ()
requireSourceObservation (SourceGraphObservation graph _ mutable) phase = do
  unchanged <- revalidateDependencySources mutable
  unless unchanged (throwIO InterfaceSourceObservationChanged)
  let sourceKey summary = (ms_mod summary,ms_hsc_src summary)
      observed = Map.fromList [(sourceKey summary,summary)
        | ModuleNode _ summary <- mgModSummaries' graph, isJust (ml_hs_file (ms_location summary))]
  forM_ [summary | ModuleNode _ summary <- mgModSummaries' phase
      , isJust (ml_hs_file (ms_location summary))] $ \summary ->
    case Map.lookup (sourceKey summary) observed of
      Just actual | ms_hs_hash actual == ms_hs_hash summary
          && ml_hs_file (ms_location actual) == ml_hs_file (ms_location summary) -> pure ()
      _ -> throwIO (InterfacePhaseSourceChanged
        (unitString (moduleUnit (ms_mod summary)),moduleNameString (ms_mod_name summary)))

data LexicalInstallInputs
  = ExactLexicalInputs SourceGraphObservation ModuleGraph
      [(ExactIfaceArtifact,[(String,String)])] CheckedValueImportAuthority GeneratedScaffoldImportAuthority
  | CheckedValueLexicalInputs SourceGraphObservation ModuleGraph [ExactIfaceArtifact]
  | SourceCompatibilityInputs SourceGraphObservation ModuleGraph [ExactIfaceArtifact]
  | CompletedPrefixLexicalInputs SourceGraphObservation ModuleGraph [ExactIfaceArtifact]
  | WorldLexicalInputs SourceGraphObservation ModuleGraph WorldLexicalImports CheckedValueImportAuthority

-- Physical views are private intermediates. Only this completed transition
-- claims lexical installation, paired with its actual hydrated HPT/environment.
data InstalledLexicalInterfaces = InstalledLexicalInterfaces CycleInterfaceViews
  HydratedExactInterfaces LexicalInstallInputs HscEnv

installedLexicalEnvironment :: InstalledLexicalInterfaces -> HscEnv
installedLexicalEnvironment (InstalledLexicalInterfaces _ _ _ environment) = environment

installLexicalInterfaces :: CycleInterfaceViews -> HydratedExactInterfaces -> LexicalInstallInputs
  -> IO (Either String InstalledLexicalInterfaces)
installLexicalInterfaces views hydrated inputs = do
  let environment = hydratedExactEnvironment hydrated
      phaseGraph = case inputs of
        ExactLexicalInputs _ graph _ _ _ -> graph
        CheckedValueLexicalInputs _ graph _ -> graph
        SourceCompatibilityInputs _ graph _ -> graph
        CompletedPrefixLexicalInputs _ graph _ -> graph
        WorldLexicalInputs _ graph _ _ -> graph
      observation = case inputs of
        ExactLexicalInputs observed _ _ _ _ -> observed
        CheckedValueLexicalInputs observed _ _ -> observed
        SourceCompatibilityInputs observed _ _ -> observed
        CompletedPrefixLexicalInputs observed _ _ -> observed
        WorldLexicalInputs observed _ _ _ -> observed
  requireSourceObservation observation phaseGraph
  let projected = case inputs of
        ExactLexicalInputs _ graph lexical checked scaffold ->
          projectExactLexicalGraph graph lexical checked scaffold environment
        CheckedValueLexicalInputs _ graph artifacts -> do
          let captured = closureSelectionInputs (hydratedExactInputs hydrated)
          _ <- selectVerifiedValueInterfaces captured artifacts
          pure (environment {hsc_mod_graph=graph},[(artifact,[]) | artifact <- artifacts])
        SourceCompatibilityInputs _ graph artifacts ->
          pure (environment {hsc_mod_graph=graph},[(artifact,[]) | artifact <- artifacts])
        CompletedPrefixLexicalInputs _ graph artifacts ->
          pure (environment {hsc_mod_graph=graph},[(artifact,[]) | artifact <- artifacts])
        WorldLexicalInputs observed graph lexical checked -> projectWorldLexicalGraph observed graph lexical checked environment
  case projected of
    Left reason -> pure (Left reason)
    Right (selected,rows) -> do
      case inputs of
        WorldLexicalInputs {} -> requireSourceObservation observation (hsc_mod_graph selected)
        _ -> pure ()
      physical <- forM rows $ \(artifact,_) -> do
        (captured,home) <- either (throwIO . InterfaceCapturedSelectionFailure) pure
          (hydratedInterfaceProduct hydrated artifact)
        view <- materializeCapturedInterfaceView views (hm_iface home) (verifiedExactInterfaceBody captured)
        let owner = mi_module (hm_iface home)
        registerBackedInterface selected owner (exactSha256 artifact) view
        location <- backedInterfaceLocation owner (exactSha256 artifact) view
        pure ((owner,mi_hsc_src (hm_iface home)),location)
      let locations = Map.fromList physical
          replace node@(ModuleNode edges summary)
            | isNothing (ml_hs_file (ms_location summary))
            , Just location <- Map.lookup (ms_mod summary,ms_hsc_src summary) locations =
                ModuleNode edges (summary {ms_location=location,ms_hspp_file=ml_hi_file location})
            | otherwise = node
          replace node = node
          installed = selected {hsc_mod_graph=mkModuleGraph (map replace (mgModSummaries' (hsc_mod_graph selected)))}
      pure (Right (InstalledLexicalInterfaces views hydrated inputs installed))

restoreLexicalInterfacePhaseForPhase :: InstalledLexicalInterfaces -> PhaseHomeAuthority
  -> IO (Either String (PhaseHomeAuthority,InstalledLexicalInterfaces))
restoreLexicalInterfacePhaseForPhase (InstalledLexicalInterfaces views previous inputs _) authority = do
  selected <- restoreHydratedInterfacePhase authority previous
  advanced <- advancePhaseHomeAuthority authority selected
  installed <- installLexicalInterfaces views selected inputs
  case installed of
    Left reason -> pure (Left reason)
    Right current -> do
      settled <- advancePhaseAuthorityEnvironment advanced (installedLexicalEnvironment current)
      pure (Right (settled,current))

data PipelineVariant = PipelineVariant
  { pvLabel :: String
    -- ^ Prefix on this variant's own error messages.
  , pvPurpose :: CompilePurpose
    -- ^ Original request purpose, shared by all compile variants.
  , pvExactScope :: Maybe ExactScope
  , pvSourceRoute :: SourceRoute
  , pvWorldOriginalBindings :: Map.Map Name SymbolIdentity
  , pvWorldCompletedDependencies :: Maybe WorldPrivateCompletion
  , pvDependencyBasis :: Maybe CompilerDependencyBasis
  , pvWorldOperand :: Maybe WorldCellOperandInputs
    -- ^ Operation-local exact input; never a sealed reusable SOURCE owner.
  , pvHostBindingTypeInputs :: Maybe WorldSourceInputBasis -> IO [WorldTypeClosureEntry]
    -- ^ This operation's selected TYPE inputs, resolved before the target callback.
  , pvCompilerProducer :: Maybe CompilerProducerIdentity
  , pvImportCapture :: ImportCaptureRoute
    -- ^ The protected target and its compiler-owned support import.
  , pvDownsweepExcludes :: [ModuleName]
    -- ^ Modules @depanal@ must NOT try to summarise (the session path's
    -- source-less @Val.G\<g\>@ ifaces). Empty on the normal path.
  , pvPlan :: Maybe WorldSourceInputBasis -> CycleInterfaceViews -> Bool -> ModuleName -> SourceGraphObservation -> ModuleGraph -> Maybe ExactScope -> MatchedImportDriver -> Ghc PhaseEnvironmentPlan
    -- ^ @pvPlan compilerViewDirectory timingEnabled targetName downsweepGraph selectedExactScope@.
  , pvGeneratedInstanceCheck :: Maybe GeneratedInstanceRecipe
  , pvTransformParsed :: Maybe WorldSourceInputBasis -> Map.Map (String,String) CanonicalInterfaceAdmission -> ModuleName -> HscEnv -> ModSummary -> NativeParsedModule -> IO NativeParsedModule
  }

-- Only a held route has a source namespace. The cell route additionally
-- owns its lexical inputs and the single place to issue a selected receipt.
data SourceRoute = FilesystemRoute | PublicRoute !WorldSourceHeaders | CellRoute !WorldSourceInputBasis

pvWorldNamespace :: PipelineVariant -> Maybe WorldSourceHeaders
pvWorldNamespace variant = case pvSourceRoute variant of
  FilesystemRoute -> Nothing
  PublicRoute sources -> Just sources
  CellRoute inputs -> Just (wsibSourceHeaders inputs)

pvWorldSources :: PipelineVariant -> Maybe WorldSourceInputBasis
pvWorldSources variant = case pvSourceRoute variant of
  CellRoute inputs -> Just inputs
  _ -> Nothing

isWorldCell :: PipelineVariant -> Bool
isWorldCell = isJust . pvWorldSources

capturedSource :: PipelineVariant -> FilePath -> Bool
capturedSource variant path = isJust (pvWorldNamespace variant >>= \h -> WS.lookupSource (worldNamespace h) path)

-- Operation-local source admission reuses the actual held facts. Only its
-- explicit selected-source receipt leaves the compile; no callback owns a world.
data WorldSourceInputBasis = WorldSourceInputBasis
  { wsibOwner :: WorldInputReader
  , wsibFacts :: WorldInputFacts
  , wsibSourceHeaders :: WorldSourceHeaders
  , wsibQualifiedGraph :: Maybe ModuleGraph
  , wsibReceipt :: IORef (Maybe (WorldSourceSelection, CompletedWorldImportAdmission))
  , wsibDemand :: ParsedModuleDemand
  , wsibAccumulated :: IORef HydratedInterfaceClosure
  , wsibImports :: WorldImportBasis
  , wsibPrefix :: WorldPrefixLexicalOwners
  , wsibDeclarations :: [VerifiedWorldDeclarationSurface]
  , wsibIntents :: [ImportIntent]
  , wsibHydratedImports :: HydratedExactInterfaces
  }

requireWorldSourceInputBasis :: Maybe WorldSourceInputBasis -> IO WorldSourceInputBasis
requireWorldSourceInputBasis = maybe (throwIO WorldCellCorrupt) pure

-- Issued only from the actual completed declaration prefix. This projection
-- retains lexical ownership without its GHC homes, source paths or buffers.
newtype WorldPrefixLexicalOwners = WorldPrefixLexicalOwners (Map.Map ModuleName String)

mergeWorldLexicalOwners :: [Map.Map ModuleName String] -> IO (Map.Map ModuleName String)
mergeWorldLexicalOwners = foldM insert Map.empty . concatMap Map.toAscList
  where
    insert owners (name,unit) = do
      forM_ (Map.lookup name owners) $ \previous -> unless (previous == unit) $
        throwIO (WorldInputsFailure WorldInputsCorrupt "World lexical import has conflicting exact units")
      pure (Map.insert name unit owners)

-- TYPE custody and lexical adjacency are separate: requirement-only rows
-- hydrate GHC details but never become lexical imports or native grants.
-- Discovery retains source/proof candidates; the completed basis also retains
-- canonical source validation and its hydrated interface environment.
data WorldImportStageInputs = WorldImportStageInputs
  { stageImportTypeInputs :: !(Map.Map (String,String) WorldTypeClosureEntry)
  , stageImportCandidates :: !(Map.Map (String,String) (WorldImportCandidate PendingWorldPhysicalSource))
  }

data WorldImports selection = WorldImports
  { worldImportTypeInputs :: !(Map.Map (String,String) WorldTypeClosureEntry)
  , worldImportCandidates :: !(Map.Map (String,String) (WorldImportCandidate WorldPhysicalSource))
  , worldImportValidatedSources :: ![ValidatedOriginalSources]
  , worldImportSelection :: !selection
  }

-- Only a qualified inventory can reach phase installation. A discovery
-- changing the inventory must establish its lexical selection again.
type WorldImportBasis = WorldImports WorldLexicalImports

data WorldPhysicalSource
  = PendingWorldSource
  | QualifiedWorldSource !ValidatedSourceModule

pendingWorldImportCandidate :: WorldImportCandidate PendingWorldPhysicalSource
  -> WorldImportCandidate WorldPhysicalSource
pendingWorldImportCandidate = \case
  AdmittedDeclarationFacade facade -> AdmittedDeclarationFacade facade
  AdmittedSourcelessOriginal scope artifact proof edges -> AdmittedSourcelessOriginal scope artifact proof edges
  PhysicalWorldImportCandidate scope artifact proof _ edges ->
    PhysicalWorldImportCandidate scope artifact proof PendingWorldSource edges

type WorldImportRow = (ExactIfaceArtifact,[WorldImportOwner])

-- Phase environments can differ in ordering and physical homes. They
-- share the validated edges and source proofs, never an installed HPT.
data WorldLexicalImports = WorldLexicalImports
  { worldImportReach :: !WorldImportReach
  , worldLexicalImportGraph :: [WorldImportRow]
  , worldVirtualImportGraph :: [WorldImportRow]
  , worldPhysicalImports :: !(Map.Map Module (ExactIfaceArtifact, ModSummary))
  , worldPhysicalNodes :: [ModuleGraphNode]
  , worldPhysicalSources :: [DependencySource]
  }

-- Reuse exact lexical edge policy, then retain the actual validated physical
-- nodes. Only source-less rows receive captured interface views in Finder.
projectWorldLexicalGraph :: SourceGraphObservation -> ModuleGraph -> WorldLexicalImports -> CheckedValueImportAuthority -> HscEnv
  -> Either String (HscEnv,[(ExactIfaceArtifact,[(String,String)])])
projectWorldLexicalGraph (SourceGraphObservation observedGraph _ _) sourceGraph lexical checked environment = do
  let proofs = worldPhysicalImports lexical
      physicalOwners = Map.keysSet proofs
  actualRows <- forM [node | node@(ModuleNode _ summary) <- mgModSummaries' sourceGraph
      , ms_mod summary `Set.member` physicalOwners] $ \node -> case node of
    ModuleNode _ summary -> do
      (_,expected) <- maybe (Left "World physical lexical source lacks its admitted proof") Right (Map.lookup (ms_mod summary) proofs)
      unless (ms_hsc_src summary == HsSrcFile
          && ms_hs_hash summary == ms_hs_hash expected
          && ml_hs_file (ms_location summary) == ml_hs_file (ms_location expected))
          (Left ("World physical lexical source differs from its admitted proof: "
            ++ showSDocUnsafe (ppr (ms_mod summary)) ++ "; source=" ++ show (ms_hsc_src summary)
            ++ "; hash=" ++ show (ms_hs_hash summary) ++ "; expected=" ++ show (ms_hs_hash expected)
            ++ "; path=" ++ show (ml_hs_file (ms_location summary))
            ++ "; expected-path=" ++ show (ml_hs_file (ms_location expected))))
      Right (ms_mod summary,node)
    _ -> Left "World physical lexical source lost its module node"
  let actual = Map.fromList actualRows
  unless (Map.size actual == length actualRows) (Left "World physical lexical source is duplicated")
  let observedSources = Map.fromList [(ms_mod summary,node)
        | node@(ModuleNode _ summary) <- mgModSummaries' observedGraph,ms_hsc_src summary == HsSrcFile]
  selectedPhysical <- Map.traverseWithKey (\owner (_,expected) -> do
    observed <- maybe (Left "World physical lexical source lacks its issued observation") Right (Map.lookup owner observedSources)
    case observed of
      ModuleNode _ summary -> unless
        (ms_hs_hash summary == ms_hs_hash expected
          && ml_hs_file (ms_location summary) == ml_hs_file (ms_location expected))
        (Left "World physical lexical observation differs from its admitted proof")
      _ -> Left "World physical lexical observation lost its source node"
    pure observed) proofs
  let ordinary = mkModuleGraph [node | node <- mgModSummaries' sourceGraph,case node of
        ModuleNode _ summary -> ms_mod summary `Set.notMember` physicalOwners
        _ -> True]
  (selected,_) <- projectExactLexicalGraph ordinary (worldLexicalImportGraph lexical) checked
    noGeneratedScaffoldImports environment
  nodes <- forM (mgModSummaries' (hsc_mod_graph selected)) $ \node -> case node of
    ModuleNode edges summary | ms_mod summary `Set.member` physicalOwners -> do
      physical <- maybe (Left "World physical lexical projection lost its selected node") Right
        (Map.lookup (ms_mod summary) selectedPhysical)
      case physical of
        ModuleNode originalEdges original -> Right
          (ModuleNode (Set.toAscList (Set.fromList (edges ++ originalEdges))) original)
        _ -> Left "World physical lexical projection selected a non-source node"
    _ -> Right node
  pure (selected {hsc_mod_graph=mkModuleGraph nodes},worldVirtualImportGraph lexical)

readWorldImportBasis :: WorldSourceHeaders -> WorldInputReader -> HscEnv -> WorldInputFacts
  -> [VerifiedWorldDeclarationSurface] -> [ImportIntent] -> ParsedModuleDemand -> IO WorldImportStageInputs
readWorldImportBasis = readWorldImportBasisWithRoots Set.empty

readWorldImportBasisWithRoots :: Set.Set (String,String) -> WorldSourceHeaders -> WorldInputReader -> HscEnv -> WorldInputFacts
  -> [VerifiedWorldDeclarationSurface] -> [ImportIntent] -> ParsedModuleDemand -> IO WorldImportStageInputs
readWorldImportBasisWithRoots graphDemandedRoots headers owner environment facts declarations intents parsed = do
  -- The World Finder gives captured sources a fresh HOME search, excluding
  -- source-less TYPE locations while preserving this compiler's package facts.
  sourceEnvironment <- WG.installWorldFinder (worldGraph "world.cell.source_headers_" headers) environment
  forM_ (moduleImportRequests parsed) $ \(name,raw,boot) -> do
    let qualifier = renameRawPkgQual (hsc_unit_env environment) name raw
        home = homeUnitId (hsc_home_unit environment)
        key = (unitString home,moduleNameString name)
        selected = qualifier == NoPkgQual || qualifier == ThisPkg home
        authored = AuthoredSourceImport name raw `elem` intents
    when (selected && (boot == IsBoot || authored) && worldHasSelectedPrimary facts key) $ do
      found <- findImportedModule sourceEnvironment name qualifier
      case found of
        Found location actual
          | (unitString (moduleUnit actual),moduleNameString (moduleName actual)) == key
          , isJust (ml_hs_file location) -> pure ()
        _ -> throwIO (WorldInputsFailure WorldInputsUnavailable
          "current source import lacks captured source")
  lexicalRoots <- fmap Set.fromList $ fmap catMaybes $ forM (moduleImportRequests parsed) $ \(name,raw,boot) -> do
    let qualifier = renameRawPkgQual (hsc_unit_env environment) name raw
        home = homeUnitId (hsc_home_unit environment)
        selected = case qualifier of
          NoPkgQual -> Just (unitString home,moduleNameString name)
          ThisPkg unit | unit == home -> Just (unitString unit,moduleNameString name)
          _ -> Nothing
        authored = AuthoredSourceImport name raw `elem` intents
    case selected of
      Just key | boot == NotBoot, not authored, worldHasSelectedPrimary facts key -> do
        found <- findImportedModule sourceEnvironment name qualifier
        -- A captured current source is qualified by the existing source
        -- validator, including its exact bytes and SOURCE/boot graph.
        pure $ case found of
          Found location actual
            | (unitString (moduleUnit actual),moduleNameString (moduleName actual)) == key
            , isJust (ml_hs_file location) -> Nothing
          _ -> Just key
      _ -> pure Nothing
  -- Audited expansion inputs are implicit compiler dependencies, not lexical
  -- imports. TYPE presence cannot substitute for their selected Original role.
  let carriedQuoter = worldHasSelectedPrimary facts
        (unitString (homeUnitId (hsc_home_unit environment)),moduleNameString bashQuoteQuoterOwner)
  quoteRoots <- if not (moduleDemandHasBashQuotes parsed) then pure Set.empty else
    fmap Set.fromList $ fmap catMaybes $ forM (Set.toAscList bashQuoteRequiredOwners) $ \name -> do
      let actual = mkModule (homeUnitAsUnit (hsc_home_unit environment)) name
          key = (unitString (moduleUnit actual),moduleNameString name)
      found <- findImportedModule sourceEnvironment name NoPkgQual
      case found of
        -- Only a genuinely fresh source recipe can rely on source downsweep.
        -- Selected implicit inputs stay in the basis even when equal source
        -- exists; source qualification checks that source separately.
        Found location selected | not carriedQuoter, not (worldHasSelectedPrimary facts key), selected == actual
          , isJust (ml_hs_file location) -> pure Nothing
        _ -> do
          unless (isJust (worldOriginalReferenceFor facts actual)) $ do
            -- A syntactic candidate has not authenticated its quoter yet.
            -- Missing recipe authority refuses the supported expression;
            -- it cannot classify an unknown/shadowed quoter as unavailable.
            emitWorldAcquisitionRejection "literal Bash expansion input" "<held Context association>"
              ("literal Bash expansion lacks its selected Original; owner=" ++ fst key ++ ":" ++ snd key)
            throwIO WorldCellUnsupported
          pure (Just key)
  let home = homeUnitId (hsc_home_unit environment)
      headerSourceRoots = Set.fromList
        [ key
        | (name,raw,NotBoot) <- moduleImportRequests parsed
        , let qualifier = renameRawPkgQual (hsc_unit_env environment) name raw
        , let key = (unitString home,moduleNameString name)
        , (qualifier == NoPkgQual || qualifier == ThisPkg home)
        , AuthoredSourceImport name raw `notElem` intents
        , worldHasSelectedPrimary facts key
        ]
      roots = Set.unions [lexicalRoots,headerSourceRoots,quoteRoots,graphDemandedRoots]
  if Set.null roots then pure (WorldImportStageInputs Map.empty Map.empty) else do
    entries <- readWorldTypeInputs owner environment facts (Set.toAscList roots)
      >>= either (throwIO . WorldInputsFailure WorldInputsCorrupt) pure
    let headerRoots = Set.fromList [(unitString (homeUnitId (hsc_home_unit environment)),moduleNameString name)
          | (name,raw,NotBoot) <- moduleImportRequests parsed
          , let qualifier = renameRawPkgQual (hsc_unit_env environment) name raw
          , qualifier == NoPkgQual || qualifier == ThisPkg (homeUnitId (hsc_home_unit environment))]
        sourceImports key entry = do
          let artifact = worldTypeEntryArtifact entry
              iface = worldTypeEntryInterface entry
          unless ((exactUnit artifact,exactModule artifact) == key
              && (unitString (moduleUnit (mi_module iface)),moduleNameString (moduleName (mi_module iface))) == key) $
            throwIO (WorldInputsFailure WorldInputsCorrupt "World import candidate has a conflicting owner")
          unless (mi_hsc_src iface == HsSrcFile) $
            throwIO (ExecutionSourceUnsupported key)
          case worldTypeEntryEvidence entry of
            evidence@(ModuleInterfaceEvidence proof) | isSourceOriginal (canonicalOrigin proof) -> do
              imports <- maybe (unsupported "candidate imports" key evidence) pure (canonicalSourceImports proof)
              unless (all (\(_,_,boot,_) -> not boot) imports) $
                throwIO (ExecutionSourceUnsupported key)
              let edges = Set.toAscList (Set.fromList [(unit,name) | (_,name,_,Just unit) <- imports])
              unless (all (`Map.member` entries) edges) $
                throwIO (WorldInputsFailure WorldInputsCorrupt "World import candidate lacks its exact TYPE association")
              pure (proof,edges)
            evidence -> unsupported "candidate imports" key evidence
    -- Classify physical backing once, before traversing admitted canonical
    -- adjacency. Failed physical qualification cannot fall back to source-less
    -- custody. TYPE-only owners without physical source remain undiscovered.
    physical <- foldM (\candidates (key,entry) -> do
      found <- findImportedModule sourceEnvironment (mkModuleName (snd key)) (ThisPkg (homeUnitId (hsc_home_unit environment)))
      case found of
        Found location actual
          | (unitString (moduleUnit actual),moduleNameString (moduleName actual)) == key
          , isJust (ml_hs_file location) -> do
              (proof,edges) <- sourceImports key entry
              let scope | key `Set.member` headerRoots = DirectHeaderSourceRoot
                        | otherwise = GraphDemandedSourceCandidate
              pure (Map.insert key (PhysicalWorldImportCandidate scope (worldTypeEntryArtifact entry)
                proof PendingWorldPhysicalSource edges) candidates)
        _ -> do
          let requests = [(boot == IsBoot,AuthoredSourceImport name raw `elem` intents)
                | (name,raw,boot) <- moduleImportRequests parsed
                , let qualifier = renameRawPkgQual (hsc_unit_env environment) name raw
                , qualifier == NoPkgQual || qualifier == ThisPkg (homeUnitId (hsc_home_unit environment))
                , moduleNameString name == snd key]
          unless (not (any (\(boot,authored) -> boot || authored) requests)) $
            throwIO (WorldInputsFailure WorldInputsUnavailable
              ("current source import lacks captured source; owner="
                ++ boundedDiagnosticText 2048 (fst key ++ ":" ++ snd key)
                ++ "; SOURCE=" ++ show (any fst requests)
                ++ "; authored=" ++ show (any snd requests)
                ++ "; selected-import-root=" ++ show (key `Set.member` roots)))
          pure candidates) Map.empty (Map.toAscList entries)
    let discover seen candidates [] = pure candidates
        discover seen candidates (key:rest)
          | key `Set.member` seen = discover seen candidates rest
          | otherwise = do
              let next = Set.insert key seen
              case Map.lookup key candidates of
                Just (AdmittedDeclarationFacade _) -> discover next candidates rest
                Just (AdmittedSourcelessOriginal _ _ _ edges) -> discover next candidates (edges ++ rest)
                Just (PhysicalWorldImportCandidate _ _ _ _ edges) -> discover next candidates (edges ++ rest)
                Nothing -> do
                  entry <- maybe (throwIO (WorldInputsFailure WorldInputsCorrupt
                    "World import candidate lost its selected TYPE owner")) pure (Map.lookup key entries)
                  case verifiedJoin entry of
                    Just facade -> discover next (Map.insert key (AdmittedDeclarationFacade facade) candidates) rest
                    Nothing -> do
                      (proof,edges) <- sourceImports key entry
                      let candidate = AdmittedSourcelessOriginal PhysicalParentClosureCandidate
                            (worldTypeEntryArtifact entry) proof edges
                      discover next (Map.insert key candidate candidates) (edges ++ rest)
    discovered <- discover Set.empty physical (Set.toAscList roots ++ Map.keys physical)
    let path = \case
          AdmittedDeclarationFacade _ -> WorldImportFacade
          AdmittedSourcelessOriginal _ _ _ edges -> WorldImportSourceless edges
          PhysicalWorldImportCandidate _ _ _ _ edges -> WorldImportPhysical edges
        reasons = [(DirectLexicalImportRoot,key) | key <- Set.toAscList lexicalRoots]
          ++ [(RecipeOrLexicalClosureCandidate,key) | key <- Set.toAscList quoteRoots]
          ++ [(PhysicalParentClosureCandidate,key) | key <- Set.toAscList graphDemandedRoots]
          ++ [(PhysicalParentClosureCandidate,key) | key <- Map.keys physical]
    scopes <- either (throwIO . WorldInputsFailure WorldInputsCorrupt) pure
      (classifyWorldImportScopes reasons (Map.map path discovered))
    candidates <- Map.traverseWithKey (\key candidate -> case candidate of
      AdmittedSourcelessOriginal _ artifact proof edges -> do
        scope <- maybe (throwIO (WorldInputsFailure WorldInputsCorrupt
          "World source-less import lost its provenance path")) pure (Map.lookup key scopes)
        pure (AdmittedSourcelessOriginal scope artifact proof edges)
      other -> pure other) discovered
    pure (WorldImportStageInputs entries candidates)
  where
    verifiedJoin entry
      | LexicalJoinEvidence <- worldTypeEntryEvidence entry = find
          (\facade -> worldTypeEntryArtifact entry == verifiedWorldDeclarationInterface facade
            && any (\selected -> worldTypeEntryArtifact selected == worldTypeEntryArtifact entry
                && worldTypeEntryEvidence selected == LexicalJoinEvidence)
                (verifiedWorldDeclarationTypeInputs facade)) declarations
      | otherwise = Nothing
    unsupported :: String -> (String,String) -> ExactInterfaceEvidence -> IO value
    unsupported stage (unit,name) evidence = throwIO (WorldInputsFailure WorldInputsCorrupt
      ("carried import lacks canonical source-import provenance; phase=" ++ stage
        ++ "; owner=" ++ boundedDiagnosticText 2048 (unit ++ ":" ++ name)
        ++ "; evidence=" ++ case evidence of
          ModuleInterfaceEvidence proof -> case canonicalOrigin proof of
            SourceOriginal _ -> "module/source-original missing imports"
            NativeAuthoredDeclaration _ -> "module/native-authored-declaration"
          LocalNativeDeclarationEvidence _ -> "local-native-declaration"
          LexicalJoinEvidence -> "lexical-join"
          CheckedValueEvidence -> "checked-value"))

worldImportEntries :: WorldImportBasis -> [WorldTypeClosureEntry]
worldImportEntries = Map.elems . worldImportTypeInputs

-- Only the initial qualification can ask other Worlds for detached support.
-- A later extension must qualify the actual newly reached HOME sources.
type WorldSiblingQualification = Set.Set ModuleName -> IO (Maybe [WorldSupportNode])
data WorldImportPass
  = InitialWorldImports WorldSiblingQualification
  | DiscoveredWorldImports ModuleGraph

qualifyWorldImportSources :: IORef HydratedInterfaceClosure -> WorldSourceHeaders -> WorldImportPass
  -> WorldImports () -> Ghc WorldImportBasis
qualifyWorldImportSources accumulated headers pass initial = do
  let (actual,sibling) = case pass of
        InitialWorldImports borrow -> (Nothing,Just borrow)
        DiscoveredWorldImports graph -> (Just graph,Nothing)
  reach <- either (liftIO . throwIO . WorldInputsFailure WorldInputsCorrupt) pure
    (reachedWorldImports actual initial)
  let reached = reachedOwners reach
      entries = worldImportTypeInputs initial
      candidates = worldImportCandidates initial
      proofs = Map.mapMaybeWithKey (\key -> \case
        PhysicalWorldImportCandidate _ _ proof PendingWorldSource _ | key `Set.member` reached -> Just proof
        _ -> Nothing) candidates
  validation <- if Map.null proofs then pure Nothing else do
    environment <- getSession
    private <- liftIO (readIORef accumulated)
    inputs <- either (liftIO . throwIO) pure
      (hydratedClosureAsCapturedInputs private >>= \captured -> worldSourceValidationInputs headers sibling entries captured proofs)
    (validated,selectedKeys) <- withHeldWorldSourceRefusal $
      validateCanonicalSourceInputs inputs Nothing (hsc_mod_graph environment) (Map.keys proofs)
    unless (selectedKeys == Map.keysSet proofs) $
      liftIO (throwIO (WorldInputsFailure WorldInputsCorrupt "World physical import validation changed its selected owners"))
    pure (Just validated)
  let admit key = \case
        AdmittedDeclarationFacade facade -> pure (AdmittedDeclarationFacade facade)
        AdmittedSourcelessOriginal scope artifact proof edges ->
          pure (AdmittedSourcelessOriginal scope artifact proof edges)
        candidate@(PhysicalWorldImportCandidate scope artifact proof PendingWorldSource edges)
          | key `Set.member` reached -> do
              source <- maybe (liftIO (throwIO (WorldInputsFailure WorldInputsCorrupt
                "World physical import lost its validated source"))) pure
                (validation >>= Map.lookup key . validatedOriginalSourceModules)
              let actualEdges = Set.toAscList (Set.fromList
                    [(unit,name) | (_,name,_,Just unit) <- validatedSourceImports source])
              unless (actualEdges == edges) $
                liftIO (throwIO (WorldInputsFailure WorldInputsCorrupt "World physical import changed its canonical adjacency"))
              pure (PhysicalWorldImportCandidate scope artifact proof (QualifiedWorldSource source) edges)
          | otherwise -> pure candidate
        candidate@(PhysicalWorldImportCandidate _ _ _ (QualifiedWorldSource _) _) -> pure candidate
  admitted <- Map.traverseWithKey admit candidates
  -- Admission can only supply missing physical witnesses. The adjacency
  -- equality above preserves the reach issued for this candidate inventory.
  let inventory = initial {worldImportCandidates=admitted
        , worldImportValidatedSources=worldImportValidatedSources initial ++ maybe [] pure validation}
  basis <- either (\detail -> liftIO $ do
    emitWorldAcquisitionRejection "world source lexical qualification" "<held captured source>" detail
    throwIO WorldCellCorrupt) pure (projectWorldImportBasis reach inventory)
  forM_ validation $ \validated -> liftIO $
    accumulateHydratedInterfaces accumulated (hydratedExactInputs (validatedOriginalInputs validated))
  pure basis

-- The initial target header does not include imports from fresh source modules.
-- Complete their selected physical parents after downsweep, using the same
-- captured TYPE and source classifier as the initial basis. Prior candidate
-- classifications remain authoritative when the graph reaches them again.
completeWorldImportBasis :: WorldSourceHeaders -> IORef HydratedInterfaceClosure -> WorldInputReader -> HscEnv
  -> WorldInputFacts -> [VerifiedWorldDeclarationSurface] -> [ImportIntent]
  -> ParsedModuleDemand -> WorldImportBasis -> HydratedExactInterfaces -> ModuleGraph
  -> Ghc (WorldImportBasis, HydratedExactInterfaces)
completeWorldImportBasis headers accumulated owner sourceEnvironment facts declaration intents parsed initial initialHydrated graph = do
  let home = homeUnitId (hsc_home_unit sourceEnvironment)
      graphRoots = Set.fromList
        [ (unitString home,moduleNameString (unLoc name))
        | ModuleNode _ summary <- mgModSummaries' graph
        , ms_hsc_src summary == HsSrcFile
        , isJust (ml_hs_file (ms_location summary))
        , (qualifier,name) <- ms_textual_imps summary ++ ms_srcimps summary
        , qualifier == NoPkgQual || qualifier == ThisPkg home
        ]
      newRoots
        | worldPrimaryKeysCoveredBy facts (worldImportCandidates initial) = Set.empty
        | otherwise = Set.filter (worldHasSelectedPrimary facts) graphRoots
            `Set.difference` Map.keysSet (worldImportCandidates initial)
  completed <- if Set.null newRoots && coversTypeOwners (worldImportReach (worldImportSelection initial))
    then pure initial
    else do
      let inventory = initial {worldImportSelection=()}
      expanded <- if Set.null newRoots then pure inventory else do
        discovered <- liftIO (readWorldImportBasisWithRoots newRoots headers owner sourceEnvironment
          facts declaration intents parsed)
        entries <- either (liftIO . throwIO . WorldInputsFailure WorldInputsCorrupt) pure
          (mergeWorldTypeInputs [] [worldImportTypeInputs initial,stageImportTypeInputs discovered])
        candidates <- either (liftIO . throwIO . WorldInputsFailure WorldInputsCorrupt) pure
          (mergeWorldImportCandidates (worldImportCandidates initial)
            (Map.map pendingWorldImportCandidate (stageImportCandidates discovered)))
        pure inventory {worldImportTypeInputs=entries,worldImportCandidates=candidates}
      qualifyWorldImportSources accumulated headers (DiscoveredWorldImports graph) expanded
  if Set.null newRoots && length (worldImportValidatedSources completed) == length (worldImportValidatedSources initial)
    then do
      -- Hydration predates driver discovery. Keep the selected TYPE inputs
      -- in the environment that now owns the closed Finder and source graph.
      restored <- liftIO (restoreHydratedInterfaceEnvironment initialHydrated sourceEnvironment)
      pure (completed,restored)
    else do
      current <- getSession
      private <- liftIO (readIORef accumulated)
      hydrated <- liftIO (hydrateWorldImportBasis private completed current)
      liftIO (accumulateHydratedInterfaces accumulated (hydratedExactInputs hydrated))
      pure (completed,hydrated)

-- Candidate availability comes only from the discovery/validation owner.
-- Header roots and actual regular source imports select from that one map;
-- transitive TYPE requirements do not become additional lexical roots.
reachedWorldImports :: Maybe ModuleGraph -> WorldImports selection -> Either String WorldImportReach
reachedWorldImports actual basis = do
  let candidates = worldImportCandidates basis
      graphRoots = Set.fromList
        [ (unitString (moduleUnit (ms_mod summary)),moduleNameString (unLoc name))
        | graph <- maybe [] pure actual
        , ModuleNode _ summary <- mgModSummaries' graph
        , ms_hsc_src summary == HsSrcFile
        , isJust (ml_hs_file (ms_location summary))
        , (qualifier,name) <- ms_textual_imps summary ++ ms_srcimps summary
        , case qualifier of
            NoPkgQual -> True
            ThisPkg unit -> unit == toUnitId (moduleUnit (ms_mod summary))
            OtherPkg _ -> False ]
      path = \case
        AdmittedDeclarationFacade _ -> WorldImportFacade
        AdmittedSourcelessOriginal _ _ _ edges -> WorldImportSourceless edges
        PhysicalWorldImportCandidate _ _ _ _ edges -> WorldImportPhysical edges
      sourcelessScopes = Map.mapMaybe (\case
        AdmittedSourcelessOriginal scope _ _ _ -> Just scope
        _ -> Nothing) candidates
      physicalScopes = Map.mapMaybe (\case
        PhysicalWorldImportCandidate scope _ _ _ _ -> Just scope
        _ -> Nothing) candidates
  reachWorldImports (graphRoots <$ actual) (Map.keysSet (worldImportTypeInputs basis))
    (Map.map path candidates) sourcelessScopes physicalScopes

projectWorldImportBasis :: WorldImportReach -> WorldImports selection -> Either String WorldImportBasis
projectWorldImportBasis reach basis = do
  let reached = reachedOwners reach
      candidates = worldImportCandidates basis
      artifactFor = \case
        AdmittedDeclarationFacade facade -> verifiedWorldDeclarationInterface facade
        AdmittedSourcelessOriginal _ artifact _ _ -> artifact
        PhysicalWorldImportCandidate _ artifact _ _ _ -> artifact
      key artifact = (exactUnit artifact,exactModule artifact)
  forM_ (Set.toAscList reached) $ \owner -> do
    candidate <- maybe (Left "World lexical import lacks its admitted candidate") Right (Map.lookup owner candidates)
    unless (key (artifactFor candidate) == owner)
      (Left "World import candidate has a conflicting full owner")
  let selected = Map.restrictKeys candidates reached
      -- A verified facade owns its chosen instance and family inventory.
      -- Its implementation TYPE requirements are never lexical edges.
      declarations = [(verifiedWorldDeclarationInterface facade,[]) | AdmittedDeclarationFacade facade <- Map.elems selected]
      sourceless = [(artifact,edges)
        | AdmittedSourcelessOriginal _ artifact _ edges <- Map.elems selected]
      physicalKeys = Set.fromList
        [owner | (owner,PhysicalWorldImportCandidate {}) <- Map.toAscList selected]
  let covered = concatMap (Set.toAscList . Set.intersection physicalKeys . Map.keysSet . validatedOriginalSourceModules)
        (worldImportValidatedSources basis)
  unless (Set.fromList covered == physicalKeys && length covered == Set.size physicalKeys)
    (Left "World physical lexical import lacks unique validation")
  physical <- forM (worldImportValidatedSources basis) $ \validated -> do
    let batchKeys = physicalKeys `Set.intersection` Map.keysSet (validatedOriginalSourceModules validated)
        batchSelected = Map.restrictKeys selected batchKeys
        nodes = [node | node@(ModuleNode _ summary) <- mgModSummaries' (validatedOriginalGraph validated)
          , (unitString (moduleUnit (ms_mod summary)),moduleNameString (ms_mod_name summary)) `Set.member` batchKeys]
        summaries = [summary | ModuleNode _ summary <- nodes]
        owners = Set.fromList [(unitString (moduleUnit (ms_mod summary)),moduleNameString (ms_mod_name summary))
          | summary <- summaries,ms_hsc_src summary == HsSrcFile,isJust (ml_hs_file (ms_location summary))]
    unless (owners == batchKeys && length summaries == Set.size batchKeys)
      (Left "qualified source selection lost its exact regular source summaries")
    let rows = [(artifact,edges) | PhysicalWorldImportCandidate _ artifact _ _ edges <- Map.elems batchSelected]
        current = validatedOriginalEvidence validated
        modules = [node | node <- dependencyModules current
          , (dependencyModuleUnit node,dependencyModuleName node) `Set.member` batchKeys]
        checkedSources = Map.mapMaybe (\case
          PhysicalWorldImportCandidate _ _ _ (QualifiedWorldSource source) _ -> Just source
          _ -> Nothing) batchSelected
    unless (Set.fromList [(dependencyModuleUnit node,dependencyModuleName node) | node <- modules] == batchKeys
        && Map.keysSet checkedSources == batchKeys
        && all (\node -> maybe False ((== dependencyModuleSource node) . validatedSourceLogicalPath)
          (Map.lookup (dependencyModuleUnit node,dependencyModuleName node) checkedSources)) modules)
      (Left "qualified source lost its authenticated source evidence")
    pure (rows,nodes,map validatedSourceProof (Map.elems checkedSources))
  let (batches,graphs,proofs) = unzip3 physical
      virtual = declarations ++ sourceless
      rows = concat batches
      nodes = concat graphs
      artifacts = Map.fromList
        [(mkModule (stringToUnit (exactUnit artifact)) (mkModuleName (exactModule artifact)),artifact)
        | (artifact,_) <- rows]
      summaries = Map.fromList [(ms_mod summary,summary) | ModuleNode _ summary <- nodes]
      owners = Map.intersectionWith (,) artifacts summaries
  unless (Map.size owners == length rows && Map.size owners == length nodes)
    (Left "World physical lexical proof lost its exact source roster")
  pure basis {worldImportSelection=WorldLexicalImports reach (virtual ++ rows) virtual owners nodes (concat proofs)}

-- Discovery can introduce regular sources absent from GHC's downsweep.
-- Keep the raw selection for driver matching. Phase installation consumes
-- the selection for the actual observed graph, which may have more roots.
worldQualifiedSourceGraph :: WS.WorldSources -> WorldImportBasis -> ModuleGraph -> IO (ModuleGraph,WorldImportBasis)
worldQualifiedSourceGraph sources basis actual = do
  let lexical = worldImportSelection basis
  timing <- readTimingEnabled
  emitCount timing "world.cell.qualified_source_owners" (toInteger (Map.size (worldPhysicalImports lexical)))
  unless (WS.verifySources sources (worldPhysicalSources lexical) == Right ()) (throwIO WorldCellUnavailable)
  let current = mgModSummaries' actual
      key summary = (ms_mod summary,ms_hsc_src summary)
      initial = Map.fromList [(key summary,summary) | ModuleNode _ summary <- current]
      additional = worldPhysicalNodes lexical
      insert (known,added) node = case node of
        ModuleNode _ summary -> case Map.lookup (key summary) known of
          Nothing -> pure (Map.insert (key summary) summary known,node:added)
          Just previous -> do
            unless (ms_hs_hash previous == ms_hs_hash summary
              && ml_hs_file (ms_location previous) == ml_hs_file (ms_location summary))
              (throwIO WorldCellCorrupt)
            pure (known,added)
        _ -> throwIO WorldCellCorrupt
  (_,selected) <- foldM insert (initial,[]) additional
  if null selected then pure (actual,basis) else do
    let graph = mkModuleGraph (current ++ reverse selected)
        original = worldImportReach lexical
        extend = do
          reach <- reachedWorldImports (Just graph) basis
          if reachedOwners reach == reachedOwners original
            then pure basis
            else projectWorldImportBasis reach basis
    observed <- if coversTypeOwners original then pure basis else
      either (throwIO . WorldInputsFailure WorldInputsCorrupt) pure extend
    pure (graph,observed)

accumulateHydratedInterfaces :: IORef HydratedInterfaceClosure -> HydratedInterfaceClosure -> IO ()
accumulateHydratedInterfaces reference addition = do
  previous <- readIORef reference
  combined <- either throwIO pure (mergeHydratedInterfaceClosures [previous,addition])
  writeIORef reference combined

hydrateWorldImportBasis :: HydratedInterfaceClosure -> WorldImportBasis -> HscEnv -> IO HydratedExactInterfaces
hydrateWorldImportBasis private basis environment = do
  inputs <- either throwIO pure (capturedInterfaceInputs (map worldTypeEntryVerifiedInterface (worldImportEntries basis)))
  hydrateInterfaceInputsWithPrior environment private inputs

-- Make rebuilds phase environments from its load graph. Reinstall the same
-- admitted interfaces there, while keeping lexical instance reachability on
-- the exact source-import graph rather than the broader TYPE requirement set.
restoreWorldImportBasis :: CycleInterfaceViews -> SourceGraphObservation -> HydratedExactInterfaces
  -> CheckedValueImportAuthority -> WorldImportBasis -> HscEnv -> IO HscEnv
restoreWorldImportBasis views observation previous checkedValues basis environment
  | null (worldImportEntries basis) = pure environment
  | otherwise = do
      lexical <- worldImportBasisLexicalInputs observation checkedValues basis environment
      hydrated <- restoreHydratedInterfaceEnvironment previous environment
      installed <- installLexicalInterfaces views hydrated lexical
        >>= either (throwIO . WorldInputsFailure WorldInputsCorrupt) pure
      pure (installedLexicalEnvironment installed)

worldImportBasisLexicalInputs :: SourceGraphObservation -> CheckedValueImportAuthority -> WorldImportBasis
  -> HscEnv -> IO LexicalInstallInputs
worldImportBasisLexicalInputs observation checkedValues basis environment = do
  let lexical = worldImportSelection basis
      graph = worldVirtualImportGraph lexical
      owners = Set.fromList [(exactUnit artifact,exactModule artifact) | (artifact,_) <- graph]
      key summary = (unitString (moduleUnit (ms_mod summary)),moduleNameString (ms_mod_name summary))
      nodes = mgModSummaries' (hsc_mod_graph environment)
  unless (null [() | ModuleNode _ summary <- nodes, key summary `Set.member` owners
      , isJust (ml_hs_file (ms_location summary))]) $
    throwIO (WorldInputsFailure WorldInputsCorrupt "carried interface collides with current source")
  let ordinary (ModuleNode _ summary) = key summary `Set.notMember` owners
      ordinary _ = True
  pure (WorldLexicalInputs observation (mkModuleGraph (filter ordinary nodes)) lexical checkedValues)

restoreWorldImportBasisForPhase :: CycleInterfaceViews -> SourceGraphObservation -> HydratedExactInterfaces
  -> CheckedValueImportAuthority -> WorldImportBasis -> PhaseHomeAuthority -> IO (PhaseHomeAuthority,HydratedExactInterfaces)
restoreWorldImportBasisForPhase views observation previous checkedValues basis authority = do
  lexical <- if null (worldImportEntries basis) then pure Nothing
    else Just <$> worldImportBasisLexicalInputs observation checkedValues basis (phaEnvironment authority)
  selected <- restoreHydratedInterfacePhase authority previous
  advanced <- advancePhaseHomeAuthority authority selected
  ready <- case lexical of
    Nothing -> pure (phaEnvironment advanced)
    Just inputs -> installedLexicalEnvironment <$> (installLexicalInterfaces views selected inputs
      >>= either (throwIO . WorldInputsFailure WorldInputsCorrupt) pure)
  settled <- advancePhaseAuthorityEnvironment advanced ready
  bound <- bindHydratedInterfacePhase selected ready
  pure (settled,bound)

-- Ordered physical aliases and their selected Original evidence belong to
-- one immutable capture. This basis conveys neither a lease nor permission to
-- use paths as ambient filesystem coordinates. Fresh driver inputs have their
-- own verification at product issuance.
data WorldSourceBasis = WorldSourceBasis !WS.WorldSources !(Maybe SourceSelectedOriginals)

data WorldSourceSelection = WorldSourceSelection !WorldSourceBasis
  [((String,String,Bool),[(DependencyQualifier,String,Bool,String)])] WorldImportBasis
  (Map.Map (String,String) CanonicalInterfaceAdmission) (Maybe CanonicalOriginalInputs)

candidateManifestFor :: PipelineSelection result -> Maybe FilePath
candidateManifestFor (PreparedProducts path) = path
candidateManifestFor (PreparedSegmentProducts _ path) = path
candidateManifestFor (WithTypedSegmentPreparation _ inner) = candidateManifestFor inner
candidateManifestFor (CheckedEnvironmentProducts path) = Just path
candidateManifestFor (WithCompilerExecution _ _ selection) = candidateManifestFor selection
candidateManifestFor (WithPreparedModuleCompletion _ selection) = candidateManifestFor selection
candidateManifestFor (WithCompilerDependencyExchange _ selection) = candidateManifestFor selection
candidateManifestFor _ = Nothing

executionGrantFor :: PipelineSelection result -> CompilerExecutionGrant
executionGrantFor (WithCompilerExecution grant _ _) = grant
executionGrantFor (WithPreparedModuleCompletion _ selection) = executionGrantFor selection
executionGrantFor (WithCompilerDependencyExchange _ selection) = executionGrantFor selection
executionGrantFor (WithTypedSegmentPreparation _ selection) = executionGrantFor selection
executionGrantFor _ = serialCompilerExecutionGrant

executorFor :: PipelineSelection result -> Maybe CompilerExecutor
executorFor (WithCompilerExecution _ executor _) = Just executor
executorFor (WithPreparedModuleCompletion _ selection) = executorFor selection
executorFor (WithCompilerDependencyExchange _ selection) = executorFor selection
executorFor (WithTypedSegmentPreparation _ selection) = executorFor selection
executorFor _ = Nothing

completionFactoryFor :: PipelineSelection result -> Maybe PreparedModuleCompletion
completionFactoryFor (WithCompilerExecution _ _ selection) = completionFactoryFor selection
completionFactoryFor (WithPreparedModuleCompletion factory _) = Just factory
completionFactoryFor (WithCompilerDependencyExchange _ inner) = completionFactoryFor inner
completionFactoryFor (WithTypedSegmentPreparation _ selection) = completionFactoryFor selection
completionFactoryFor _ = Nothing

typedPreparationFor :: PipelineSelection result -> Maybe TypedSegmentPreparation
typedPreparationFor (WithTypedSegmentPreparation prepare _) = Just prepare
typedPreparationFor (WithCompilerExecution _ _ inner) = typedPreparationFor inner
typedPreparationFor (WithPreparedModuleCompletion _ inner) = typedPreparationFor inner
typedPreparationFor (WithCompilerDependencyExchange _ inner) = typedPreparationFor inner
typedPreparationFor _ = Nothing

typedPlanFor :: PipelineSelection result -> Maybe TypedSegmentPlan
typedPlanFor (PreparedSegmentProducts plan _) = Just plan
typedPlanFor (WithTypedSegmentPreparation _ inner) = typedPlanFor inner
typedPlanFor (WithCompilerExecution _ _ inner) = typedPlanFor inner
typedPlanFor (WithPreparedModuleCompletion _ inner) = typedPlanFor inner
typedPlanFor (WithCompilerDependencyExchange _ inner) = typedPlanFor inner
typedPlanFor _ = Nothing

-- Body demand is a property of the request, not of whether its environment
-- came from a session. GHC still loads and finalizes the complete selected
-- source graph for both tiers; only the native STG handoff is demand-driven.
nativeBodyTier :: CompilePurpose -> TierPolicy
nativeBodyTier purpose
  -- Explicit certification prepares the complete source cohort. Optional
  -- native originals satisfy ordinary demand without expanding fresh work.
  | originalPurpose purpose == CertifyHomeProductsCompile = OptimizeEveryModule
  | otherwise = OptimizeCoreReachable

compilerProducerFor :: PipelineVariant -> Maybe String
compilerProducerFor variant = case pvCompilerProducer variant of
  Just (CompilerProducerIdentity producer) -> Just (hexBytes producer)
  Nothing -> Nothing

-- The worker owns one interpreter. An interrupted retirement leaves it
-- unusable; a later request must not borrow its partially unloaded symbols.
data ResidentAvailability = ResidentAvailable | ResidentBusy | ResidentPoisoned | ResidentClosed
  deriving (Eq)

data CompilerTransactionFailure
  = CompilerTransactionBusy
  | CompilerTransactionPoisoned
  | CompilerTransactionReleased
  | CompilerTransactionWrongThread
  | CompilerTransactionFailed
  deriving (Eq, Show)

instance Exception CompilerTransactionFailure

data CompilerPhase = CompilerReady | CompilerRunning | CompilerFailed | CompilerClosed
  deriving (Eq)

-- A loader can physically load an object before its registry update fails.
-- Only successful settlement can confirm the attempt's interpreter boundary.
data InterpreterAttemptState = InterpreterConfirmed | InterpreterMutationPending
  deriving (Eq)

-- Legacy value injection is mutable and cannot select a completed exact view.
data ExactReuseAdmission = ScopeAuthenticatedValueInputs | UnsealedSessionValueInputs

exactReuseAdmission :: ExactScope -> Maybe SessionScope -> ExactReuseAdmission
exactReuseAdmission scope session
  | null requested = ScopeAuthenticatedValueInputs
  | scopePurpose scope == NoCheckedPurpose = UnsealedSessionValueInputs
  | all ((`Set.member` admitted) . moduleNameString) requested = ScopeAuthenticatedValueInputs
  | otherwise = UnsealedSessionValueInputs
  where
    requested = maybe [] (map renderSessionModule . ssValIfaces) session
    admitted = Set.fromList (map exactModule (scopeValueInterfaces scope))

data RecoveryWorkspace = RecoveryWorkspace PackagePreparationContext FatIfaceCache
  OwnerInterfaceCache PreparedBodyCache OriginalProjectionCache !PackageBranch !HomeSharing

-- The expansions belong to their package checkpoint. Two
-- different demands can both match the same owner roster. A private stage
-- hands its issued checkpoint to its successor before either is published.
data PackageBranch = PackageBranch !(Maybe RequestUnique.Unique) !RequestUnique.Unique
  !PackageExpansionWork

newPackageBranch :: Maybe PackageRecoveryCheckpoint -> IO PackageBranch
newPackageBranch prior = case prior of
  Nothing -> PackageBranch Nothing <$> RequestUnique.newUnique <*> newPackageExpansionWork emptyPackageExpansions
  Just (PackageRecoveryCheckpoint _ _ relation issued) ->
    PackageBranch (Just issued) <$> RequestUnique.newUnique <*> newPackageExpansionWork relation

compilerPackageExpansion :: RecoveryWorkspace -> PackageExpansionWork
compilerPackageExpansion (RecoveryWorkspace _ _ _ _ _ (PackageBranch _ _ expansion) _) = expansion

compilerPackagePreparation :: RecoveryWorkspace -> PackagePreparationContext
compilerPackagePreparation (RecoveryWorkspace packages _ _ _ _ _ _) = packages

compilerFatIface :: RecoveryWorkspace -> FatIfaceCache
compilerFatIface (RecoveryWorkspace _ fat _ _ _ _ _) = fat

compilerOwnerIface :: RecoveryWorkspace -> OwnerInterfaceCache
compilerOwnerIface (RecoveryWorkspace _ _ owners _ _ _ _) = owners

compilerPreparedBodies :: RecoveryWorkspace -> PreparedBodyCache
compilerPreparedBodies (RecoveryWorkspace _ _ _ bodies _ _ _) = bodies

compilerOriginalProjections :: RecoveryWorkspace -> OriginalProjectionCache
compilerOriginalProjections (RecoveryWorkspace _ _ _ _ projections _ _) = projections

compilerPreviewSharing :: RecoveryWorkspace -> HomeSharing
compilerPreviewSharing (RecoveryWorkspace _ _ _ _ _ _ sharing) = sharing

freshRecoveryWorkspace :: ExactInputOwner -> PackagePreparationContext -> IO RecoveryWorkspace
freshRecoveryWorkspace inputOwner packages = RecoveryWorkspace packages
  <$> newFatIfaceCache <*> newOwnerInterfaceCache <*> newPreparedBodyCache <*> newOriginalProjectionCacheWithRowOwner inputOwner
  <*> newPackageBranch Nothing <*> pure PrivateHomes

-- Persistent owners contain immutable completed facts, not mutable loader maps.
data RecoverySnapshot = RecoverySnapshot
  !FatIfaceSnapshot !OwnerInterfaceSnapshot !PreparedBodySnapshot !OriginalProjectionSnapshot

data HomeRecoverySlice = HomeRecoverySlice !Module !PackagePreparationContext !RecoverySnapshot

data PackageRecoveryCheckpoint = PackageRecoveryCheckpoint !PackagePreparationContext !RecoverySnapshot
  !PackageExpansions !RequestUnique.Unique

data PackageRecoveryOwner = PackageRecoveryOwner !PackagePreparationContext !(IORef PackageRecoveryCheckpoint)

newPackageRecoveryOwner :: ExactInputOwner -> PackagePreparationContext -> IO PackageRecoveryOwner
newPackageRecoveryOwner inputOwner packages = do
  initial <- freshRecoveryWorkspace inputOwner packages
  empty <- freezeRecoverySnapshot initial >>= freezePackageRecovery initial
  PackageRecoveryOwner packages <$> newIORef empty

readPackageRecovery :: PackageRecoveryOwner -> IO PackageRecoveryCheckpoint
readPackageRecovery (PackageRecoveryOwner _ checkpoint) = readIORef checkpoint

freezeRecoverySnapshot :: RecoveryWorkspace -> IO RecoverySnapshot
freezeRecoverySnapshot workspace = RecoverySnapshot
  <$> freezeFatIfaceCache (compilerFatIface workspace)
  <*> freezeOwnerInterfaceCache (compilerOwnerIface workspace)
  <*> freezePreparedBodyCache (compilerPreparedBodies workspace)
  <*> freezeOriginalProjectionCache (compilerOriginalProjections workspace)

thawRecoverySnapshot :: PackageRecoveryCheckpoint -> RecoverySnapshot -> IO RecoveryWorkspace
thawRecoverySnapshot prior@(PackageRecoveryCheckpoint packages _ _ _)
    (RecoverySnapshot fat owners bodies projections) = RecoveryWorkspace packages
  <$> thawFatIfaceCache fat <*> thawOwnerInterfaceCache owners
  <*> thawPreparedBodyCache bodies <*> thawOriginalProjectionCache projections
  <*> newPackageBranch (Just prior) <*> pure PrivateHomes

-- Keep the selected owner and extend only its compatible alternatives.
-- Neither incomplete loads nor mutable cache cells enter these snapshots.
mergeRecoverySnapshots :: RecoverySnapshot -> RecoverySnapshot -> RecoverySnapshot
mergeRecoverySnapshots (RecoverySnapshot fat owners bodies raw) (RecoverySnapshot added declarations prepared projected) =
  let combined = mergePreparedBodySnapshots owners declarations bodies prepared
  in RecoverySnapshot (mergeFatIfaceSnapshots fat added) (mergeOwnerInterfaceSnapshots owners declarations)
       combined (mergeOriginalProjectionSnapshots raw projected)

mergeHomeRecovery :: [ModuleProduct] -> HomeRecoverySlice -> HomeRecoverySlice -> HomeRecoverySlice
mergeHomeRecovery products prior@(HomeRecoverySlice owner packages earlier) (HomeRecoverySlice incoming basis later)
  | owner == incoming && samePackagePreparationContext packages basis =
      let RecoverySnapshot fat owners bodies raw = mergeRecoverySnapshots earlier later
      in HomeRecoverySlice owner packages (RecoverySnapshot fat owners bodies
          (issuedProjectionSnapshot owner (map productAllocation products) bodies raw))
  | otherwise = prior

selectHomeRecoverySlice :: PackagePreparationContext -> RecoverySnapshot -> Module -> [ModuleProduct] -> HomeRecoverySlice
selectHomeRecoverySlice packages (RecoverySnapshot fat owners bodies projections) owner products =
  let selected = Set.singleton owner
      retained = restrictPreparedBodySnapshot selected bodies
  in HomeRecoverySlice owner packages (RecoverySnapshot
      (restrictFatIfaceSnapshot selected fat) (restrictOwnerInterfaceSnapshot selected owners)
      retained (issuedProjectionSnapshot owner (map productAllocation products) retained projections))

selectCanonicalRecoverySlice :: PackagePreparationContext -> RecoverySnapshot -> BS.ByteString
  -> OriginalVersion -> Maybe HomeRecoverySlice
selectCanonicalRecoverySlice packages (RecoverySnapshot fat owners bodies raw) domain version = do
  let owner = originalVersionOwner version
  selected <- certifiedBodySnapshot domain version bodies
  pure (HomeRecoverySlice owner packages (RecoverySnapshot
      (restrictFatIfaceSnapshot Set.empty fat) (restrictOwnerInterfaceSnapshot Set.empty owners)
      selected (issuedProjectionSnapshot owner [] selected raw)))

freezePackageRecovery :: RecoveryWorkspace -> RecoverySnapshot -> IO PackageRecoveryCheckpoint
freezePackageRecovery (RecoveryWorkspace packages _ _ _ _ (PackageBranch _ issued work) _) snapshot = do
  expansions <- freezePackageExpansions work
  evaluate (PackageRecoveryCheckpoint packages (selectPackageSnapshot packages snapshot) expansions issued)

selectPackageSnapshot :: PackagePreparationContext -> RecoverySnapshot -> RecoverySnapshot
selectPackageSnapshot packages (RecoverySnapshot fat owners bodies projections) =
  let environment = packagePreparationEnvironment packages
      keep owner = not (isHomeUnit (hsc_home_unit environment) (moduleUnit owner))
      packageOwners = selectOwnerInterfaceSnapshot keep owners
  in RecoverySnapshot (selectFatIfaceSnapshot keep fat) packageOwners
       (packagePreparedBodySnapshot packages packageOwners bodies)
       (emptyOriginalProjectionSnapshot projections)

preparePackageRecoveryPublication :: PackageRecoveryOwner -> RecoveryWorkspace -> RecoverySnapshot -> IO (IO ())
preparePackageRecoveryPublication owner@(PackageRecoveryOwner packages destination)
    workspace@(RecoveryWorkspace basis _ _ _ _ (PackageBranch origin _ _) _) snapshot = do
  PackageRecoveryCheckpoint previousBasis previous expansion current <- readPackageRecovery owner
  unless (samePackagePreparationContext packages basis && samePackagePreparationContext packages previousBasis)
    (throwIO WorldCellCorrupt)
  -- A private successor may already be based on the issued checkpoint.
  -- Preserve its identity only when the publication still has that base.
  checkpoint <- if origin == Just current then freezePackageRecovery workspace snapshot else do
    joined <- RequestUnique.newUnique
    let merged@(RecoverySnapshot _ owners bodies _) =
          mergeRecoverySnapshots previous (selectPackageSnapshot packages snapshot)
    selected <- rebasePackageExpansions packages owners bodies expansion (compilerPackageExpansion workspace)
    evaluate (PackageRecoveryCheckpoint packages merged selected joined)
  pure (writeIORef destination checkpoint)

refreshModuleRecovery :: PackagePreparationContext -> RecoverySnapshot -> CompletedModuleVersion -> CompletedModuleVersion
refreshModuleRecovery packages snapshot node = node
  {completedModuleRecovery=selectHomeRecoverySlice packages snapshot (payloadOwner (gmePayload (completedModuleEntry node)))
      (completedModuleProducts node)}

refreshOriginalRecovery :: PackagePreparationContext -> RecoverySnapshot -> CompletedOriginalVersion -> CompletedOriginalVersion
refreshOriginalRecovery packages snapshot node = node
  {completedOriginalRecovery=selectHomeRecoverySlice packages snapshot (mi_module (hm_iface (completedOriginalHome node))) []}

evictCompilerRecovery :: RecoveryWorkspace -> (Module -> Bool) -> IO ()
evictCompilerRecovery caches stale = do
  evictFatIfaceMatching (compilerFatIface caches) stale
  evictOwnerInterfaceMatching (compilerOwnerIface caches) stale
  evictPreparedBodyMatching (compilerPreparedBodies caches) stale
  evictOriginalProjectionMatching (compilerOriginalProjections caches) stale

-- Only initialization issues this fixed package/NameCache owner. Attempts
-- borrow its shared package cells and allocate independent HOME resolution.
data CompilerBootContext = CompilerBootContext HscEnv PackageFinderFacts

data CompilerBootFailure = CompilerBootContainsHomeInterfaces
  deriving Show
instance Exception CompilerBootFailure

universeBootEnvironment :: CompilerUniverse -> HscEnv
universeBootEnvironment universe = case universeBoot universe of
  CompilerBootContext environment _ -> environment

universePackageFinder :: CompilerUniverse -> PackageFinderFacts
universePackageFinder universe = case universeBoot universe of
  CompilerBootContext _ finder -> finder

-- An ordinary compile holds the exclusive compiler lease, but END on a
-- lane borrowing only input bytes can still retire backing concurrently.
-- Version commits replace just the two related maps. World accounting
-- belongs to the index and never travels through a pending version write.
data OrdinaryVersions = OrdinaryVersions
  { ordinarySourceVersions :: !WorldModuleVersions
  , ordinaryOriginalVersions :: !(Map.Map (Module, HomeDependencyDigest, Maybe String) CompletedOriginalVersion)
  }

data CompilerUniverse = CompilerUniverse
  { universeBoot :: CompilerBootContext
  , universeOrdinaryVersions :: !(IORef OrdinaryVersions)
  , universeRecovery :: PackageRecoveryOwner
  , universeInterpreter :: IORef CompilerInterpreterState
  , universeOriginalInputs :: ExactInputOwner
  , universePackageAssociation :: Maybe ServicePackageAssociation
  , universeWorlds :: CompilerWorldCache
  , universeWorldDirectory :: Maybe FilePath
  }

-- Immutable logical inputs and the NameCache-bound HPT have separate owners.
-- This realization is indexed by its universe and strongly borrowed by one
-- active compiler scope through confirmed END.
-- Only actual World acquisition issues this accelerator. Transport strings
-- are compared at the scope boundary; they do not construct held bindings.
newtype IssuedWorldRealization = IssuedWorldRealization String deriving (Eq)

worldRealizationText :: IssuedWorldRealization -> String
worldRealizationText (IssuedWorldRealization value) = value

newWorldRealization :: BS.ByteString -> IO IssuedWorldRealization
newWorldRealization instanceNonce = do
  unique <- RequestUnique.hashUnique <$> RequestUnique.newUnique
  pure (IssuedWorldRealization (hexBytes instanceNonce ++ "." ++ show unique))

data HeldCompilerWorld = HeldCompilerWorld WorldInputFacts IssuedWorldRealization WorldMaterialization (IORef WorldPreparedModules)

-- A retained closed request carries correlation, never a second payload hold.
-- The scope revalidates this binding and borrows its actual held payload only
-- after the fresh executor and phase checks have succeeded.
data HeldWorldQueryBinding = HeldWorldQueryBinding !String !IssuedWorldRealization

data WorldSourceHeaders = WorldSourceHeaders
  { worldNamespace :: !WS.WorldSources
  , worldHeaderTable :: !(Maybe WG.WorldSourceHeaders)
  , worldSupportAttempt :: !(Maybe WorldSupportAttempt)
  , worldHeaderPolicy :: !WorldDependencyPolicy
  , worldPackageSource :: !PackageRootSource
  }

-- A successful publication selects a target-free graph in the held source
-- generation. Only a closed, all-primary qualification may lend HOME knots.
-- The receiver still owns its imports, package checks, Finder and output paths.
data WorldSupportNode = WorldSupportNode ![NodeKey] !WG.WorldSummary
data SelectedWorldSupport = SelectedWorldSupport !WorldDependencyPolicy !(Set.Set ModuleName)
  ![WorldSupportNode] !(Maybe HydratedInterfaceClosure) !(Maybe DriverLayout)

-- The ordered source and module rows exclude the mutable driver. Resolutions
-- and packages include the driver's imports, so only the same qualified
-- import list can use them. No generated source, flags or compiler graph
-- survives in this projection.
data DriverLayout = DriverLayout
  { layoutDriverImports :: ![(PkgQual,ModuleName)]
  , layoutDriverEdges :: ![NodeKey]
  , layoutOccupiedNames :: !(Set.Set ModuleName)
  , layoutImportEvidence :: ![DependencyImport]
  , layoutDependencies :: !DependencyEvidence
  , layoutPolicies :: !(Map.Map Module ModuleUnfoldingPolicy)
  , layoutDependenciesByOwner :: !(Map.Map HomeDependency HomeDependencyDigest)
  }

data WorldSupportAttempt = WorldSupportAttempt !CompilerBootContext ![ModuleName] !(Maybe SelectedWorldSupport) !(IORef (Maybe SelectedWorldSupport))

data WorldMaterialization = WorldMaterialization
  { worldMaterializationKey :: !FilePath
  , worldProductDirectory :: !FilePath
  , worldMaterializationSources :: !WS.WorldSources
  , worldSourceHints :: !(Set.Set String)
  , worldBackingLease :: !WorldBackingLease
  , worldBackingHeaders :: !WG.WorldSourceHeaders
  , worldBackingPrimary :: !(Maybe WorldPrimaryDecoder)
  }

data WorldPreparedModules = WorldPreparedModules HomePackageTable (Map.Map Module WS.WorldSource)
  (Maybe WorldCompletedDependencies) (Maybe (SegmentDemandScope WorldDemandBinding)) !(Maybe SelectedWorldSupport)

type WorldModuleVersions = Map.Map Module (Map.Map MemoSelectionKey (Map.Map MemoValidity CompletedModuleVersion))

-- This policy is issued only by the fixed world-cell route. The worker instance
-- owns the boot flags; captured source bytes own module-local OPTIONS pragmas.
-- Public-module metadata never issues this policy or completed dependency rows.
data WorldDependencyPolicy = WorldDependencyPolicy !BS.ByteString !BS.ByteString !BS.ByteString !BS.ByteString
  deriving (Eq, Ord)
newtype WorldCanonicalRecovery = WorldCanonicalRecovery (Map.Map OriginalVersion HomeRecoverySlice)

emptyWorldCanonicalRecovery :: WorldCanonicalRecovery
emptyWorldCanonicalRecovery = WorldCanonicalRecovery Map.empty

mergeWorldCanonicalRecovery :: WorldCanonicalRecovery -> WorldCanonicalRecovery -> WorldCanonicalRecovery
mergeWorldCanonicalRecovery (WorldCanonicalRecovery additions) (WorldCanonicalRecovery previous) =
  WorldCanonicalRecovery (Map.unionWith (mergeHomeRecovery []) previous additions)

-- The first local miss snapshots published slices once for this stage. Only
-- the live cycle or checked writer can supply the registry. No held World
-- or mutable publication cell escapes into the pending result.
type WorldSiblingOffers = IORef (Maybe [(Integer,WorldCanonicalRecovery)])
data WorldCanonicalCandidates = WorldCanonicalCandidates !WorldCanonicalRecovery !WorldSiblingOffers

noWorldCanonicalRecovery :: OriginalReceiver -> RecoveryWorkspace -> OriginalVersion -> IO OriginalLowering
noWorldCanonicalRecovery _ _ _ = pure IndependentOriginal

-- Scan the retained tickets once. Canonical bodies have their own exact
-- version check. A qualification additionally requires the same selected
-- primary and every current physical owner. Only detached rows cross this
-- boundary, never the donor's HPT, driver layout or mutable header table.
committedWorldSiblings :: CompilerWorldCache -> (WorldDependencyPolicy -> Bool) -> Maybe IssuedWorldRealization
  -> Maybe (WorldInputFacts,Set.Set ModuleName)
  -> IO ([(Integer,WorldCanonicalRecovery)],Maybe [WorldSupportNode])
committedWorldSiblings cache matches current demand = do
  (examined,donors,selected) <- foldM collect (0,[],Nothing) (Map.toDescList (cachedCompilerWorldOrder cache))
  timing <- readTimingEnabled
  emitCount timing "world.cell.sibling_tickets_examined" examined
  pure (reverse donors,selected)
  where
    -- Ranks count all other retained tickets, including uncommitted plans.
    collect previous@(count,donors,selected) (_,root) = case lookupCompilerWorld root cache of
      Just (HeldCompilerWorld facts issued _ prepared) | Just issued /= current -> do
        rank <- evaluate (count + 1)
        WorldPreparedModules _ _ completed _ support <- readIORef prepared
        case completed of
          Just (WorldCompletedDependencies donor _ recovery@(WorldCanonicalRecovery versions))
            | matches donor -> do
                let offered = if Map.null versions then donors else (rank,recovery):donors
                chosen <- evaluate $ selected <|> do
                  (receiver,required) <- demand
                  SelectedWorldSupport sourcePolicy owners rows _ _ <- support
                  guard (sourcePolicy == donor && owners == required && worldInputsSamePrimary receiver facts)
                  pure rows
                pure (rank,offered,chosen)
          _ -> pure (rank,donors,selected)
      _ -> pure previous

siblingQualification :: CompilerWorldCache -> WorldInputFacts -> WorldDependencyAttempt
  -> WorldSiblingQualification
siblingQualification cache facts
    (WorldDependencyAttempt _ reference policy _ _ (WorldCanonicalCandidates _ siblings) _ _ _ _ _ _) owners = do
  (donors,selected) <- committedWorldSiblings cache (== policy) (Just reference) (Just (facts,owners))
  writeIORef siblings (Just donors)
  pure selected

data WorldCompletedDependencies = WorldCompletedDependencies WorldDependencyPolicy WorldModuleVersions !WorldCanonicalRecovery

-- A reused source can supply a private stage's capture without publishing
-- an addition. Sealing products must preserve that private selection.
data WorldDependencyAdditions = WorldDependencyAdditions
  { stagedSourceVersions :: !WorldModuleVersions
  , stagedCanonicalRecovery :: !WorldCanonicalRecovery
  , reusedSourceVersions :: !(Map.Map Module CompletedModuleVersion)
  , stagedWorldSupport :: !(Maybe SelectedWorldSupport)
  }

pendingWorldVersions :: IORef (Maybe WorldDependencyAdditions) -> IO WorldDependencyAdditions
pendingWorldVersions ref = readIORef ref >>= maybe (throwIO CheckedPurposeMismatch) pure

data WorldDependencyAttempt = WorldDependencyAttempt
  String IssuedWorldRealization WorldDependencyPolicy !WS.WorldSources
  WorldModuleVersions !WorldCanonicalCandidates ModIfaceCache (IORef GutsMemo) (IORef RecoveryWorkspace)
  (IORef CompilerInterpreterState) !PackageRecoveryOwner !PackageRecoveryCheckpoint

-- No held world, mutable attempt, source tree or backing lease escapes in this
-- pending result. The scope resolves the actual held owner again at commit.
data PendingWorldDependencies = PendingWorldDependencies CompilerExecutor String IssuedWorldRealization WorldDependencyPolicy
  !WorldCanonicalCandidates !RecoveryWorkspace !PackageRecoveryOwner (IORef (Maybe WorldDependencyAdditions))

-- Immutable private versions remain paired with the actual pending completion
-- that issued them. Borrowing is not publication or a second attempt owner.
data WorldPrivateCompletion = WorldPrivateCompletion !PendingWorldDependencies !WorldCompletedDependencies
  !FinalizedSourceDependencies !(Map.Map Name FinalizedSourceDependencies) !(Maybe JsonSourceOrigins) !PackageRecoveryCheckpoint

emptyWorldPreparedModules :: WorldPreparedModules
emptyWorldPreparedModules = WorldPreparedModules emptyHomePackageTable Map.empty Nothing Nothing Nothing

worldDependencyPolicy :: CompilerUniverse -> WorldInputFacts -> IO WorldDependencyPolicy
worldDependencyPolicy universe facts = case universePackageAssociation universe of
  Just association
    | servicePackageProfile association == worldInputsProfile facts -> pure
        (WorldDependencyPolicy (servicePackageWorkerInstance association)
          (worldInputsProducer facts) (worldInputsProfile facts)
          (worldSourceDomainSha256 (worldInputsSources facts)))
  _ -> throwIO WorldCellCorrupt

heldWorldCellFlags :: HscEnv -> FilePath -> DynFlags
heldWorldCellFlags baseEnv directory = foldl' gopt_unset ((hsc_dflags baseEnv)
  {backend=noBackend,ghcLink=NoLink,importPaths=[],workingDirectory=Nothing
  ,hiDir=Just directory,objectDir=Just directory,stubDir=Just directory})
  [Opt_WriteInterface,Opt_WriteIfSimplifiedCore,Opt_ByteCode,Opt_ByteCodeAndObjectCode]

beginHeldWorldDependencyAttempt :: Bool -> CompilerUniverse -> HeldCompilerWorld -> Maybe WorldPrivateCompletion -> IO WorldDependencyAttempt
beginHeldWorldDependencyAttempt timing universe
    (HeldCompilerWorld facts reference (WorldMaterialization {worldMaterializationSources=namespace}) preparedRef) private = do
  policy <- worldDependencyPolicy universe facts
  WorldPreparedModules _ _ completed _ _ <- readIORef preparedRef
  committed <- case completed of
    Nothing -> pure (Map.empty,emptyWorldCanonicalRecovery)
    Just (WorldCompletedDependencies issued selected recovery)
      | issued == policy -> pure (selected,recovery)
      | otherwise -> throwIO WorldCellCorrupt
  (versions,canonicalRecovery) <- case private of
    Nothing -> pure committed
    -- Later stages must see the import's own HMI, even after recompiling
    -- identical inputs. Committed versions fill only absent memo keys.
    Just (WorldPrivateCompletion _ (WorldCompletedDependencies issued selected recovery) _ _ _ _)
      | issued == policy -> pure (overlayWorldModuleVersions selected (fst committed),
          mergeWorldCanonicalRecovery recovery (snd committed))
      | otherwise -> throwIO WorldCellCorrupt
  cache <- newIfaceCache
  memo <- newIORef Map.empty
  checkpoint <- case private of
    Nothing -> readPackageRecovery (universeRecovery universe)
    Just (WorldPrivateCompletion _ _ _ _ _ retainedPackages) -> pure retainedPackages
  let PackageRecoveryOwner expectedPackages _ = universeRecovery universe
      PackageRecoveryCheckpoint actualPackages _ _ _ = checkpoint
  unless (samePackagePreparationContext expectedPackages actualPackages) (throwIO WorldCellCorrupt)
  recovery <- selectCompilerRecoveryFromCheckpoint timing checkpoint []
  recoveryRef <- newIORef recovery
  siblings <- newIORef Nothing
  let candidates = WorldCanonicalCandidates canonicalRecovery siblings
  pure (WorldDependencyAttempt (worldInputsIdentity facts) reference policy namespace versions candidates cache memo recoveryRef (universeInterpreter universe) (universeRecovery universe) checkpoint)

worldDependencyCycle :: Bool -> WorldDependencyAttempt -> WorldModuleVersions -> CompilerUniverse -> IORef InterpreterAttemptState -> CycleState
worldDependencyCycle timing (WorldDependencyAttempt _ reference policy _ versions candidates cache memo recoveryRef _ _ checkpoint) seed universe attempt =
  TransactionCycle cache memo Nothing versions seed
    (inheritWorldCanonicalRecovery (universeWorlds universe) policy reference candidates) activate
    (universeInterpreter universe) (universePackageFinder universe) attempt
  where
    activate selected = do
      recovery <- selectCompilerRecoveryFromCheckpoint timing checkpoint
        [(owner,completedModuleRecovery node) | (owner,node) <- Map.toList selected]
      writeIORef recoveryRef recovery
      pure recovery

worldDependencyRecovery :: WorldDependencyAttempt -> IO RecoveryWorkspace
worldDependencyRecovery (WorldDependencyAttempt _ _ _ _ _ _ _ _ recoveryRef _ _ _) = readIORef recoveryRef

stageHeldWorldDependencies :: CompilerExecutor -> WorldDependencyAttempt -> PipelineVariant -> HscEnv -> FilePath -> IO PendingWorldDependencies
stageHeldWorldDependencies executor
    (WorldDependencyAttempt identity reference policy namespace previous canonicalRecovery _ memo recoveryRef interpreter packageOwner _) variant final path = do
  target <- targetModuleFor variant (hsc_mod_graph final) path
  recovery <- readIORef recoveryRef
  recoverySnapshot <- freezeRecoverySnapshot recovery
  snapshot <- readIORef memo
  epoch <- compilerInterpreterEpoch <$> readIORef interpreter
  let sourceOwners = Map.fromList
        [(ms_mod summary,source)
        | ModuleNode _ summary <- mgModSummaries' (hsc_mod_graph final)
        , ms_hsc_src summary == HsSrcFile
        , ms_mod summary /= target
        , not (isReservedSessionModuleName (moduleNameString (ms_mod_name summary)))
        , Just physical <- [normalise <$> ml_hs_file (ms_location summary)]
        , Just source <- [WS.lookupSource namespace physical]]
      eligible = Map.fromList
        [(owner,entry) | entry <- Map.elems (admittedSourceMemoSnapshot variant final snapshot)
        , let owner = payloadOwner (gmePayload entry), Map.member owner sourceOwners]
      -- The normal cycle already validated each selected source version before
      -- entering the working memo. Only captured source owners can be added;
      -- private value aliases and earlier checking targets have no such row.
      classify entry =
        let owner = payloadOwner (gmePayload entry)
            validity = gmeValidity entry
            previousVersion = do
              bySelection <- Map.lookup owner previous
              byValidity <- Map.lookup (memoSelectionKey validity) bySelection
              Map.lookup validity byValidity
        in case previousVersion of
          Just node | completedModuleEpoch node == epoch
                    , memoIssuer (completedModuleEntry node) == memoIssuer entry
                    , allocation (completedModuleEntry node) == allocation entry -> Left node
          _ -> Right entry
      allocation = fmap productAllocation . payloadProduct . gmePayload
      (reusable,fresh) = Map.mapEither classify eligible
  additions <- Map.fromListWith Map.union <$> forM (Map.elems fresh) (\entry -> do
    let owner = payloadOwner (gmePayload entry)
        products = maybe [] pure (payloadProduct (gmePayload entry))
    node <- issueCompletedModuleVersion (hsc_HPT final) entry (compilerPackagePreparation recovery) recoverySnapshot epoch products
    pure (owner,singleModuleVersion node))
  evictCompilerRecovery recovery (== target)
  _ <- evaluate (Map.size additions)
  support <- case wsibSourceHeaders <$> pvWorldSources variant of
    Just (WorldSourceHeaders _ _ (Just (WorldSupportAttempt _ _ _ proposal)) _ _) -> readIORef proposal
    _ -> pure Nothing
  pending <- newIORef (Just (WorldDependencyAdditions additions emptyWorldCanonicalRecovery reusable support))
  pure (PendingWorldDependencies executor identity reference policy canonicalRecovery recovery packageOwner pending)

-- Borrowing a successful private stage does not consume its eventual
-- publication. The admission owner already binds this continuation to one
-- executor and held World; publication remains independently one-shot.
borrowHeldWorldDependencies :: CompilerExecutor -> WorldInputFacts -> String
  -> Maybe WorldPrivateCompletion -> PendingWorldDependencies -> FinalizedSourceDependencies
  -> Map.Map Name FinalizedSourceDependencies -> Maybe JsonSourceOrigins -> IO WorldPrivateCompletion
borrowHeldWorldDependencies executor facts reference previous
    completion@(PendingWorldDependencies issued identity realization policy _ recoveryWorkspace _ pending) sources outputs jsonOrigins = do
  unless (sameCompilerExecutor executor issued && identity == worldInputsIdentity facts
      && worldRealizationText realization == reference) (throwIO WorldCellCorrupt)
  requireCompilerExecutorOpen executor
  staged <- pendingWorldVersions pending
  let additions = stagedSourceVersions staged
      recovery = stagedCanonicalRecovery staged
      reusable = reusedSourceVersions staged
  (retained,oldRecovery) <- case previous of
    Nothing -> pure (Map.empty,emptyWorldCanonicalRecovery)
    Just (WorldPrivateCompletion _ (WorldCompletedDependencies old selected known) _ _ _ _)
      | old == policy -> pure (selected,known)
      | otherwise -> throwIO WorldCellCorrupt
  snapshot <- freezeRecoverySnapshot recoveryWorkspace
  packageCheckpoint <- freezePackageRecovery recoveryWorkspace snapshot
  let refreshed = Map.map (Map.map (Map.map (refreshModuleRecovery (compilerPackagePreparation recoveryWorkspace) snapshot))) additions
      -- A warm import can reuse a prior node without publishing an
      -- addition. Its successor still needs that exact capture, even if
      -- another lane changes the committed memo before the next stage.
      selected = Map.union refreshed (Map.map singleModuleVersion reusable)
      priorOutputs = case previous of
        Nothing -> Map.empty
        Just (WorldPrivateCompletion _ _ _ known _ _) -> known
  pure (WorldPrivateCompletion completion (WorldCompletedDependencies policy
    (overlayWorldModuleVersions retained selected) (mergeWorldCanonicalRecovery recovery oldRecovery))
    sources (Map.union outputs priorOutputs) (case jsonOrigins of
      Just origins -> Just origins
      Nothing -> case previous of
        Just (WorldPrivateCompletion _ _ _ _ origins _) -> origins
        Nothing -> Nothing) packageCheckpoint)

-- Consult only the exact versions selected by this attempt. Publication
-- of a new capture follows the same guarded finish and commit as its version.
compiledWorldFinalizations :: CompiledWorldStage -> IO (Map.Map Module FinalizedModuleCapture)
compiledWorldFinalizations stage = withCompiledWorldStage stage $ \_ completion -> do
  let PendingWorldDependencies _ _ _ _ _ _ _ pending = worldCompilerCompletionDependencies completion
  reusable <- reusedSourceVersions <$> pendingWorldVersions pending
  pure (Map.mapMaybe (fmap sourceCapture . completedModuleCapture) reusable)

-- An earlier observation can have completed a source without emitting its
-- artifacts. Upgrade that exact entry only when its first capture succeeds.
attachWorldFinalizations :: String -> Map.Map (String,String) CanonicalInterfaceProof
  -> FinalizedModuleArtifacts -> WorldModuleVersions
  -> Map.Map Module CompletedModuleVersion -> WorldModuleVersions
attachWorldFinalizations producer certified artifacts additions reusable =
  Map.union fresh (Map.mapMaybe upgrade (Map.difference reusable additions))
  where
    admissions = finalizedLocalAdmissions artifacts
    attach node = node {completedModuleCapture=completedModuleCapture node <|> capture node}
    capture node = do
      let payload = gmePayload (completedModuleEntry node)
          owner = payloadOwner payload
          key = (unitString (moduleUnit owner),moduleNameString (moduleName owner))
      proof <- Map.lookup key admissions
      matchSourceReceipt producer (Map.lookup key certified) proof (payloadFinalized payload)
        (moduleFactPackageImports (payloadFacts payload))
    fresh = Map.map (Map.map (Map.map attach)) additions
    upgrade node = do
      guard (isNothing (completedModuleCapture node))
      receipt <- capture node
      pure (singleModuleVersion node {completedModuleCapture=Just receipt})

-- Only actual demanded canonical versions retain body acceleration. The
-- pending owner is still private; successful output publication commits it.
sealWorldCanonicalRecovery :: PendingWorldDependencies -> [OriginalVersion]
  -> Map.Map (String,String) CanonicalInterfaceProof -> FinalizedModuleArtifacts -> IO ()
sealWorldCanonicalRecovery (PendingWorldDependencies _ _ _ (WorldDependencyPolicy _ producer _ domain)
    _ recovery _ pending) versions certified artifacts = do
  staged <- pendingWorldVersions pending
  let captured = attachWorldFinalizations (hexBytes producer) certified artifacts
        (stagedSourceVersions staged) (reusedSourceVersions staged)
      bodies = compilerPreparedBodies recovery
      receipts = [receipt | bySelection <- Map.elems captured, byVersion <- Map.elems bySelection
        , node <- Map.elems byVersion
        , Just receipt <- [completedModuleCapture node >>= sourceOriginal]]
  mapM_ (certifyHomePreparation bodies domain) receipts
  snapshot <- freezeRecoverySnapshot recovery
  let requested = Set.fromList (map liveOriginalVersion receipts ++ versions)
      issued = Map.mapMaybe id (Map.fromSet
        (selectCanonicalRecoverySlice (compilerPackagePreparation recovery) snapshot domain) requested)
      additions = WorldCanonicalRecovery issued
  timing <- readTimingEnabled
  emitCount timing "world.cell.canonical_recovery_roots" (fromIntegral (Map.size issued))
  writeIORef pending (Just staged
    { stagedSourceVersions=captured
    , stagedCanonicalRecovery=mergeWorldCanonicalRecovery additions (stagedCanonicalRecovery staged) })

-- Local snapshots may be thawed unchanged. Other Worlds offer individual
-- bodies, each of which must be rebound before its projection can be offered.
canonicalSnapshot :: RecoveryWorkspace -> OriginalVersion -> HomeRecoverySlice
  -> IO (PreparedBodySnapshot,OriginalProjectionSnapshot)
canonicalSnapshot current version (HomeRecoverySlice owner packages (RecoverySnapshot _ _ bodies raw)) = do
  unless (owner == originalVersionOwner version
      && samePackagePreparationContext packages (compilerPackagePreparation current))
    (throwIO WorldCellCorrupt)
  pure (bodies,raw)

inheritLocalOriginal :: RecoveryWorkspace -> OriginalVersion -> HomeRecoverySlice -> IO ()
inheritLocalOriginal current version local = do
  let owner = originalVersionOwner version
  (bodies,raw) <- canonicalSnapshot current version local
  inheritPreparedBodyOwner (compilerPreparedBodies current) bodies owner
  added <- inheritOriginalProjectionSnapshot (compilerOriginalProjections current) raw owner
  timing <- readTimingEnabled
  emitCount timing "world.cell.inherited_raw_projection_alternatives" (fromIntegral added)

worldBodyDonors :: CompilerWorldCache -> (WorldDependencyPolicy -> Bool) -> Maybe IssuedWorldRealization
  -> WorldSiblingOffers -> OriginalVersion -> IO [(Integer,HomeRecoverySlice)]
worldBodyDonors cache matches current siblings version = do
  donors <- readIORef siblings >>= \case
    Just offered -> pure offered
    Nothing -> do
      (offered,_) <- committedWorldSiblings cache matches current Nothing
      writeIORef siblings (Just offered)
      pure offered
  pure [(rank,slice) | (rank,WorldCanonicalRecovery versions) <- donors
        , Just slice <- [Map.lookup version versions]]

acceptRebound :: RecoveryWorkspace -> OriginalVersion -> Integer
  -> OriginalProjectionSnapshot -> ReboundOriginal -> IO ()
acceptRebound current version rank raw rebound = do
  added <- inheritReboundOriginalProjections (compilerOriginalProjections current) raw rebound
  timing <- readTimingEnabled
  let owner = originalVersionOwner version
  emitCount timing ("world.cell.sibling_donor_rank." ++ unitString (moduleUnit owner)
    ++ ":" ++ moduleNameString (moduleName owner)) rank
  emitCount timing "world.cell.sibling_canonical_bodies" 1
  emitCount timing "world.cell.sibling_projection_offers" (fromIntegral added)

inheritWorldCanonicalRecovery :: CompilerWorldCache -> WorldDependencyPolicy -> IssuedWorldRealization
  -> WorldCanonicalCandidates -> OriginalReceiver -> RecoveryWorkspace -> OriginalVersion -> IO OriginalLowering
inheritWorldCanonicalRecovery cache policy reference (WorldCanonicalCandidates (WorldCanonicalRecovery roots) siblings)
    receiver current version = do
  case Map.lookup version roots of
    Just local -> inheritLocalOriginal current version local
    Nothing -> do
      donors <- worldBodyDonors cache (== policy) (Just reference) siblings version
      let offer (rank,slice) = do
            (prepared,raw) <- canonicalSnapshot current version slice
            pure (prepared,(rank,raw))
      inherited <- inheritOriginalVersion receiver (compilerPreparedBodies current) version (map offer donors)
      case inherited of
        OriginalUnavailable -> pure ()
        OriginalAlreadyPresent -> pure ()
        OriginalInherited rebound (rank,raw) -> acceptRebound current version rank raw rebound
  evaluate (shareOriginalLowering (activeCanonicalOriginals cache) policy)

-- A version can have one unit here, a second in a sibling World and a third
-- in a completed preview. Only the requested alternatives enter this branch.
compiledWorldHomeSharing :: CompiledWorldStage -> IO HomeSharing
compiledWorldHomeSharing (CompiledWorldStage _ completion _ _ current guard _) = do
  universe <- guard
  let cache = universeWorlds universe
      PendingWorldDependencies _ _ reference policy
        (WorldCanonicalCandidates (WorldCanonicalRecovery roots) siblings) _ _ _ =
          worldCompilerCompletionDependencies completion
      WorldDependencyPolicy _ _ _ domain = policy
      inherit version = forM_ (Map.lookup version roots) (inheritLocalOriginal current version)
      offers version = do
        donors <- worldBodyDonors cache (== policy) (Just reference) siblings version
        sibling <- forM donors $ \(rank,slice) -> do
          (bodies,raw) <- canonicalSnapshot current version slice
          pure (HomeOffer bodies (acceptRebound current version rank raw))
        originals <- ordinaryOriginalVersions <$> readIORef (universeOrdinaryVersions universe)
        let owner = originalVersionOwner version
            matching = Map.takeWhileAntitone (\(key,_,_) -> key == owner)
              (Map.dropWhileAntitone (\(key,_,_) -> key < owner) originals)
        preview <- forM (Map.elems matching) $ \row -> do
          (bodies,_) <- canonicalSnapshot current version (completedOriginalRecovery row)
          pure (HomeOffer bodies (const (readTimingEnabled >>= \enabled ->
            emitCount enabled "world.cell.preview_component_hits" 1)))
        pure (sibling ++ preview)
  pure (SharedHomes domain (shareOriginalLowering (activeCanonicalOriginals cache) policy) inherit offers)

-- A preview can reuse computation from the World that issued its source
-- domain. Its own exact scope supplies all projection and execution evidence.
withPreviewSharing :: CompilerUniverse -> Maybe ExactScope -> RecoveryWorkspace -> IO RecoveryWorkspace
withPreviewSharing universe (Just scope) workspace@(RecoveryWorkspace packages fat owners bodies raw branch _)
  | Just domain <- scopePreviewSourceDomain scope
  , Just association <- universePackageAssociation universe = do
      let matches (WorldDependencyPolicy worker producer profile source) =
            source == domain && worker == servicePackageWorkerInstance association
              && profile == servicePackageProfile association
              && hexBytes producer == scopeProducerSha256 scope
      siblings <- newIORef Nothing
      let offers version = do
            donors <- worldBodyDonors (universeWorlds universe) matches Nothing siblings version
            forM donors $ \(_,slice) -> do
              (prepared,_) <- canonicalSnapshot workspace version slice
              pure (HomeOffer prepared (const (readTimingEnabled >>= \enabled ->
                emitCount enabled "activation.world_component_hits" 1)))
          sharing = SharedHomes domain IndependentOriginal (const (pure ())) offers
      pure (RecoveryWorkspace packages fat owners bodies raw branch sharing)
withPreviewSharing _ _ workspace = pure workspace

singleModuleVersion :: CompletedModuleVersion -> Map.Map MemoSelectionKey (Map.Map MemoValidity CompletedModuleVersion)
singleModuleVersion node =
  let validity = gmeValidity (completedModuleEntry node)
  in Map.singleton (memoSelectionKey validity) (Map.singleton validity node)

-- The private transcript fixes the issuer. Its entries may gain more
-- products from the same finalization, never a different compiler knot.
overlayWorldModuleVersions :: WorldModuleVersions -> WorldModuleVersions -> WorldModuleVersions
overlayWorldModuleVersions = Map.unionWith (Map.unionWith (Map.unionWith extend))
  where
    extend selected offer
      | sameModuleIssuer selected offer = preferModuleVersion offer selected
      | otherwise = selected

mergeWorldModuleVersions :: WorldModuleVersions -> WorldModuleVersions -> WorldModuleVersions
mergeWorldModuleVersions = Map.unionWith (Map.unionWith (Map.unionWith preferModuleVersion))

commitHeldWorldDependencies :: PendingWorldDependencies -> HeldCompilerWorld -> IO ()
commitHeldWorldDependencies (PendingWorldDependencies _ identity reference policy
    _ workspace packageOwner pending)
    (HeldCompilerWorld facts issued _ preparedRef) = mask $ \restore -> do
  (next,publishPackages) <- restore $ do
    unless (identity == worldInputsIdentity facts && reference == issued) (throwIO WorldCellCorrupt)
    WorldPreparedModules table receipts previous demandScope priorSupport <- readIORef preparedRef
    (versions,oldRecovery) <- case previous of
      Nothing -> pure (Map.empty,emptyWorldCanonicalRecovery)
      Just (WorldCompletedDependencies selected retained recovery)
        | selected == policy -> pure (retained,recovery)
        | otherwise -> throwIO WorldCellCorrupt
    staged <- pendingWorldVersions pending
    let additions = stagedSourceVersions staged
        recovery = stagedCanonicalRecovery staged
        support = stagedWorldSupport staged
    snapshot <- freezeRecoverySnapshot workspace
    publishPackages <- preparePackageRecoveryPublication packageOwner workspace snapshot
    let refreshed = Map.map (Map.map (Map.map (refreshModuleRecovery (compilerPackagePreparation workspace) snapshot))) additions
        retained = mergeWorldModuleVersions refreshed versions
    -- Strict map values finish the selected slice/metadata construction here,
    -- without demanding prepared Core/STG payloads.
    _ <- evaluate (Map.size retained)
    -- A successful request can add one unit to an older immutable version,
    -- including when a different branch published while this one was pending.
    completed <- evaluate (WorldCompletedDependencies policy retained
      (mergeWorldCanonicalRecovery recovery oldRecovery))
    pure (WorldPreparedModules table receipts (Just completed) demandScope (support <|> priorSupport),publishPackages)
  -- The guarded handler serializes this owner: preparation cannot re-enter or
  -- replace its pending additions. Consume before the two nonblocking writes.
  available <- atomicModifyIORef' pending (\value -> (Nothing,isJust value))
  unless available (throwIO CheckedPurposeMismatch)
  publishPackages
  writeIORef preparedRef next

-- The same world owner accounts optional residency separately from all live
-- physical backing, including active-only and quarantined extents.
data WorldBackingState
  = WorldBackingLive !Int | WorldBackingRemoving | WorldBackingDeleted
  | WorldBackingQuarantined
newtype WorldBackingLease = WorldBackingLease (IORef WorldBackingState)
-- Live owners and indexed owners have different release boundaries. Only the
-- indexed budget charges captured bytes. Each lease owns two scratch nodes.
data WorldBackingAccounting = WorldBackingAccounting !Int !Int !WorldBackingSize
data WorldBackingSize = WorldBackingSize !Integer !Int deriving Eq

indexedBackingCharge :: WorldBackingSize -> (Integer,Int)
indexedBackingCharge (WorldBackingSize captured files) = (captured,files+scratchNodes)

-- Payloads and source namespaces have separate lifetimes. An edited
-- successor has a new payload even when its directory lease is unchanged.
-- Only authenticated inheritance can put two Worlds under one payload key.
data CachedCompilerWorld = CachedCompilerWorld !Integer !Integer !Int HeldCompilerWorld
data CompilerWorldCache = CompilerWorldCache
  { cachedCompilerWorlds :: Map.Map String CachedCompilerWorld
  , cachedCompilerWorldOrder :: Map.Map Integer String
  , nextCompilerWorldTicket :: !Integer
  , compilerWorldRetainedBytes :: !Integer
  , compilerWorldRetainedNodes :: !Int
  , activeCanonicalOriginals :: !(ActiveOriginals WorldDependencyPolicy)
  , compilerWorldPayloads :: !WorldPayloads
  , compilerWorldBackingAccounts :: Map.Map FilePath WorldBackingAccounting
  }

newCompilerWorldCache :: IO CompilerWorldCache
newCompilerWorldCache = do
  active <- newActiveOriginals
  pure (CompilerWorldCache Map.empty Map.empty 0 0 0 active emptyWorldPayloads Map.empty)

lookupCompilerWorld :: String -> CompilerWorldCache -> Maybe HeldCompilerWorld
lookupCompilerWorld root cache =
  (\(CachedCompilerWorld _ _ _ world) -> world) <$> Map.lookup root (cachedCompilerWorlds cache)

sameWorldSourceDomain :: WorldInputFacts -> WorldInputFacts -> Bool
sameWorldSourceDomain left right =
  worldInputsProducer left == worldInputsProducer right
    && worldInputsProfile left == worldInputsProfile right
    && worldSourceDomainSha256 (worldInputsSources left) == worldSourceDomainSha256 (worldInputsSources right)

-- Full admissions have no predecessor, but can select the same primary.
-- Share only its seal-limited decoder. Each World still owns its input bytes
-- and every demand supplies a fresh token under the issuing NameCache.
admitWorldPrimaryDecoder :: CompilerUniverse -> WorldInputFacts -> IO (Maybe WorldPrimaryDecoder)
admitWorldPrimaryDecoder universe facts
  | worldInputsPrimaryIsEmpty facts = pure Nothing
  | otherwise = case Map.foldr select Nothing (cachedCompilerWorlds (universeWorlds universe)) of
      Just decoder -> decoder `seq` pure (Just decoder)
      Nothing -> newWorldPrimaryDecoder (universeOriginalInputs universe) facts
  where
    select (CachedCompilerWorld _ _ _ (HeldCompilerWorld prior _ backing _)) next
      | worldInputsSamePrimary prior facts && sameWorldSourceDomain prior facts = worldBackingPrimary backing <|> next
      | otherwise = next

compilerWorldCacheCharge :: CompilerWorldCache -> (Integer,Int)
compilerWorldCacheCharge cache = (compilerWorldRetainedBytes cache,compilerWorldRetainedNodes cache)

compilerWorldLiveCharge :: CompilerWorldCache -> (Integer,Int)
compilerWorldLiveCharge cache = (0,scratchNodes * Map.size (compilerWorldBackingAccounts cache))

compilerWorldCharge :: HeldCompilerWorld -> (Integer,Int)
compilerWorldCharge (HeldCompilerWorld facts _ materialized _) =
  let (copies,nodes) = worldMaterializationCharge materialized
      (raw,entries) = worldInputsRetainedCharge facts
  in (raw + copies,entries + nodes + 1)

-- This is an optional input/backing storage policy, not a GHC heap bound or a
-- lease. A retained realization can subsequently be evicted or lose its worker.
worldAdmissionResidency :: Integer -> HeldCompilerWorld -> WorldResidency
worldAdmissionResidency limit world
  | required > limit = WorldActiveOnly (WorldStorageAllowanceExceeded required limit)
  | otherwise = WorldRetainedAtAdmission
  where required = fst (compilerWorldCharge world)

-- Scratch contains only the lease directory and its product directory.
scratchNodes :: Int
scratchNodes = 2

worldMaterializationCharge :: WorldMaterialization -> (Integer,Int)
worldMaterializationCharge _ = (0,scratchNodes)

registerWorldBacking :: HeldCompilerWorld -> CompilerWorldCache -> CompilerWorldCache
registerWorldBacking (HeldCompilerWorld facts _ materialized _) cache = case Map.lookup key (compilerWorldBackingAccounts cache) of
  Nothing -> cache
    {compilerWorldBackingAccounts=Map.insert key (WorldBackingAccounting 1 0 size) (compilerWorldBackingAccounts cache)}
  Just (WorldBackingAccounting live resident previous)
    | previous == size -> cache
        {compilerWorldBackingAccounts=Map.insert key (WorldBackingAccounting (live+1) resident size)
          (compilerWorldBackingAccounts cache)}
    | otherwise -> throw WorldQueryCorrupt
  where
    key = worldMaterializationKey materialized
    (captured,files) = capturedSourceCharge (worldInputCharges facts)
    size = WorldBackingSize captured files

-- Called only after one actual lease hold has been released successfully. An
-- index removal never calls this and cannot report physical backing released.
releaseWorldBackingAccounting :: WorldMaterialization -> Bool -> CompilerWorldCache -> CompilerWorldCache
releaseWorldBackingAccounting materialized removed cache =
  case Map.lookup key (compilerWorldBackingAccounts cache) of
    Just (WorldBackingAccounting live resident size)
      | live > 1 && not removed -> cache
          {compilerWorldBackingAccounts=Map.insert key (WorldBackingAccounting (live-1) resident size)
            (compilerWorldBackingAccounts cache)}
      | live == 1 && resident == 0 && removed -> cache
          {compilerWorldBackingAccounts=Map.delete key (compilerWorldBackingAccounts cache)}
    _ -> throw WorldQueryCorrupt
  where key = worldMaterializationKey materialized

removeCompilerWorld :: String -> CompilerWorldCache -> CompilerWorldCache
removeCompilerWorld root cache = case Map.lookup root (cachedCompilerWorlds cache) of
  Nothing -> cache
  Just (CachedCompilerWorld ticket charge entries (HeldCompilerWorld facts _ materialized _)) ->
    case (Map.lookup key (compilerWorldBackingAccounts cache),releaseWorldPayload facts (compilerWorldPayloads cache)) of
      (Just (WorldBackingAccounting live resident size),Just (remaining,(shared,rows))) | resident > 0 ->
        let (bytes,nodes) = if resident == 1 then indexedBackingCharge size else (0,0)
        in cache
        {cachedCompilerWorlds=Map.delete root (cachedCompilerWorlds cache)
        ,cachedCompilerWorldOrder=Map.delete ticket (cachedCompilerWorldOrder cache)
        ,compilerWorldRetainedBytes=compilerWorldRetainedBytes cache-charge-shared-bytes
        ,compilerWorldRetainedNodes=compilerWorldRetainedNodes cache-entries-rows-nodes
        ,compilerWorldPayloads=remaining
        ,compilerWorldBackingAccounts=Map.insert key (WorldBackingAccounting live (resident-1) size)
          (compilerWorldBackingAccounts cache)}
      _ -> throw WorldQueryCorrupt
    where
      key = worldMaterializationKey materialized

admitCompilerWorld :: Integer -> String -> HeldCompilerWorld -> CompilerWorldCache
  -> (CompilerWorldCache,[HeldCompilerWorld])
admitCompilerWorld byteLimit root world@(HeldCompilerWorld facts _ materialized _) cache
  | WorldActiveOnly _ <- worldAdmissionResidency byteLimit world = (cache,[])
  | Map.member root (cachedCompilerWorlds cache) = throw WorldQueryCorrupt
  | otherwise = case Map.lookup key (compilerWorldBackingAccounts cache) of
      Just (WorldBackingAccounting live resident size) ->
        let (backingBytes,backingNodes) = if resident == 0 then indexedBackingCharge size else (0,0)
        in trim [] cache
        {cachedCompilerWorlds=Map.insert root (CachedCompilerWorld ticket charge entries world) (cachedCompilerWorlds cache)
        ,cachedCompilerWorldOrder=Map.insert ticket root (cachedCompilerWorldOrder cache)
        ,nextCompilerWorldTicket=ticket+1
        ,compilerWorldRetainedBytes=compilerWorldRetainedBytes cache+charge+shared+backingBytes
        ,compilerWorldRetainedNodes=compilerWorldRetainedNodes cache+entries+rows+backingNodes
        ,compilerWorldPayloads=payloads
        ,compilerWorldBackingAccounts=Map.insert key (WorldBackingAccounting live (resident+1) size)
          (compilerWorldBackingAccounts cache)}
      Nothing -> throw WorldQueryCorrupt
  where
    ticket = nextCompilerWorldTicket cache
    key = worldMaterializationKey materialized
    (payloads,(shared,rows)) = retainWorldPayload facts (compilerWorldPayloads cache)
    (raw,rawEntries) = realizationCharge (worldInputCharges facts)
    (charge,entries) = (raw,rawEntries+1)
    trim evicted selected
      | compilerWorldRetainedBytes selected <= byteLimit = (selected,reverse evicted)
      | otherwise = case Map.lookupMin (cachedCompilerWorldOrder selected) of
          Just (_,oldest) -> case Map.lookup oldest (cachedCompilerWorlds selected) of
            Just (CachedCompilerWorld _ _ _ retired) -> trim (retired:evicted) (removeCompilerWorld oldest selected)
            Nothing -> throw WorldQueryCorrupt
          Nothing -> throw WorldQueryCorrupt

retainWorldMaterialization :: WorldMaterialization -> IO ()
retainWorldMaterialization (WorldMaterialization {worldBackingLease=WorldBackingLease lease}) = mask $ \_ -> do
  state <- readIORef lease
  case state of
    WorldBackingLive count | count > 0 -> writeIORef lease (WorldBackingLive (count+1))
    _ -> throwIO WorldCellCorrupt

worldMaterializationOwners :: WorldMaterialization -> IO (Maybe Int)
worldMaterializationOwners (WorldMaterialization {worldBackingLease=WorldBackingLease lease}) = do
  state <- readIORef lease
  pure $ case state of
    WorldBackingLive count -> Just count
    WorldBackingDeleted -> Just 0
    _ -> Nothing

releaseWorldMaterialization :: WorldMaterialization -> IO Bool
releaseWorldMaterialization (WorldMaterialization {worldMaterializationKey=directory,worldBackingLease=WorldBackingLease lease}) = mask $ \restore -> do
  state <- readIORef lease
  case state of
    WorldBackingLive count | count > 1 -> writeIORef lease (WorldBackingLive (count-1)) >> pure False
    WorldBackingLive 1 -> do
      writeIORef lease WorldBackingRemoving
      completed <- captureCompletion (restore (removeDirectoryRecursive directory))
      case completionResult completed of
        BodySucceeded () -> writeIORef lease WorldBackingDeleted >> pure True
        _ -> do
          writeIORef lease WorldBackingQuarantined
          finishCompletion completed
          throwIO WorldCellCorrupt
    _ -> throwIO WorldCellCorrupt

-- The caller is the service's authenticated successor issuer. Equal source
-- seals can validate that exact base's inherited backing, never select a base.
retainHeldWorldSuccessor :: IORef CompilerUniverse -> HeldCompilerWorld -> WorldSuccessorInputs -> IssuedWorldRealization
  -> (HeldCompilerWorld -> IO result) -> IO result
retainHeldWorldSuccessor universeRef (HeldCompilerWorld base _ materialized preparedRef) successorInputs reference publish = mask $ \_ -> do
  let facts = worldSuccessorFacts successorInputs
  unless (sameWorldSourceDomain base facts) (throwIO WorldCellCorrupt)
  WorldPreparedModules table receipts dependencies demandScope support <- readIORef preparedRef
  universe <- readIORef universeRef
  updatedScope <- traverse (updateSegmentDemandScope (universeBootEnvironment universe)
    [(alias,WorldBaseBinding <$> Map.lookup alias (worldInputsBindings facts)) | alias <- Set.toAscList (worldSuccessorChangedAliases successorInputs)]) demandScope
  let samePrimary = worldInputsSamePrimary base facts
      inherited | samePrimary = support
                | otherwise = Nothing
  prepared <- newIORef (WorldPreparedModules table receipts dependencies updatedScope inherited)
  unless (Map.member (worldMaterializationKey materialized) (compilerWorldBackingAccounts (universeWorlds universe)))
    (throwIO WorldCellCorrupt)
  successorMaterialization <- if samePrimary
    then pure materialized
    else do
      primary <- newWorldPrimaryDecoder (universeOriginalInputs universe) facts
      pure materialized {worldSourceHints=worldInputsSourceModuleHints facts,worldBackingPrimary=primary}
  let successor = HeldCompilerWorld facts reference successorMaterialization prepared
  charged <- evaluate (registerWorldBacking successor (universeWorlds universe))
  next <- evaluate (universe {universeWorlds=charged})
  _ <- evaluate successor
  retainWorldMaterialization materialized
  writeIORef universeRef next
  completed <- captureCompletion (publish successor)
  case completionResult completed of
    BodySucceeded _ -> finishCompletion completed
    _ -> do
      failures <- attemptReleases [(CompilerScopeRestore,
        retireCompilerWorldBacking False universeRef successor)]
      finishCompletion (appendCleanupFailures completed failures)

-- Scope/session restoration precedes this release. A successful index
-- retirement is distinct from releasing the last physical backing owner.
releaseRegisteredWorldMaterialization :: IORef CompilerUniverse -> WorldMaterialization -> IO Bool
releaseRegisteredWorldMaterialization universeRef materialized = mask $ \_ -> do
  removed <- releaseWorldMaterialization materialized
  universe <- readIORef universeRef
  let cache = universeWorlds universe
      next = if Map.member (worldMaterializationKey materialized) (compilerWorldBackingAccounts cache)
        then releaseWorldBackingAccounting materialized removed cache else cache
  _ <- evaluate next
  writeIORef universeRef universe {universeWorlds=next}
  pure removed

retireCompilerWorldBacking :: Bool -> IORef CompilerUniverse -> HeldCompilerWorld -> IO ()
retireCompilerWorldBacking timing universeRef world@(HeldCompilerWorld facts reference materialized prepared) = do
  completed <- captureCompletion $ do
    writeIORef prepared emptyWorldPreparedModules
    releaseRegisteredWorldMaterialization universeRef materialized
  universe <- readIORef universeRef
  observed <- attemptReleases $ case completionResult completed of
    BodySucceeded False -> [(CompilerScopeRestore,do
      emitCount timing "worlds.backing_owner_releases" 1
      owners <- worldMaterializationOwners materialized
      forM_ owners (emitCount timing "worlds.backing_realization_owners" . fromIntegral))]
    result -> [(CompilerScopeRestore,
      observeCompilerWorld timing universe
        (case result of BodySucceeded True -> WorldBackingRemoved; _ -> WorldBackingRemoveFailed)
        (worldInputsIdentity facts) (worldRealizationText reference) (Just world))]
  void (finishCompletion (appendCleanupFailures completed observed))

observeCompilerWorld :: Bool -> CompilerUniverse -> WorldRetentionEvent -> String -> String
  -> Maybe HeldCompilerWorld -> IO ()
observeCompilerWorld timing universe event root reference world =
  forM_ (universePackageAssociation universe) $ \association -> do
    let limits = exactInputRetentionLimits (universeOriginalInputs universe)
        backing = (\(HeldCompilerWorld _ _ materialized _) -> worldMaterializationCharge materialized) <$> world
        directory = (\(HeldCompilerWorld _ _ (WorldMaterialization {worldMaterializationKey=path}) _) -> path) <$> world
    emitWorldRetention timing event root (hexBytes (servicePackageWorkerInstance association)) reference
      (compilerWorldCharge <$> world) backing (compilerWorldCacheCharge (universeWorlds universe))
      (optionalInputByteLimit limits,originalImageCountLimit limits) directory
    let (liveBytes,liveNodes) = compilerWorldLiveCharge (universeWorlds universe)
    emitCount timing "worlds.live_backing_bytes" liveBytes
    emitCount timing "worlds.live_backing_nodes" (fromIntegral liveNodes)
    emitCount timing "worlds.retained_worlds" (fromIntegral (Map.size (cachedCompilerWorlds (universeWorlds universe))))
    forM_ world $ \(HeldCompilerWorld _ _ materialized _) -> do
      owners <- worldMaterializationOwners materialized
      forM_ owners (emitCount timing "worlds.backing_realization_owners" . fromIntegral)
    forM_ world $ \(HeldCompilerWorld _ _ _ preparedRef) -> do
      WorldPreparedModules _ receipts completed _ _ <- readIORef preparedRef
      emitCount timing "worlds.prepared_home_receipts" (fromIntegral (Map.size receipts))
      emitCount timing "worlds.completed_source_modules" $ case completed of
        Nothing -> 0
        Just (WorldCompletedDependencies _ versions _) -> fromIntegral (Map.size versions)

data WorldQueryFailure = WorldQueryUnsupported | WorldQueryUnavailable | WorldQueryCorrupt deriving Show
instance Exception WorldQueryFailure

-- The final callback is masked: its sole production consumer prepares all
-- publication metadata, then transfers this directory to the world/hold owner
-- with nonblocking writes. A failed unissued extent preserves both its primary
-- exception (including cancellation) and any cleanup failure. Failed removal
-- remains beneath the existing worker namespace for confirmed-reap cleanup.
materializeWorldSources :: FilePath -> CapturedWorldSources -> Set.Set String
  -> (WorldMaterialization -> IO result) -> IO result
materializeWorldSources = materializeWorldSourcesWithRelease (void . releaseWorldMaterialization)

materializeWorldSourcesWithRelease :: (WorldMaterialization -> IO ()) -> FilePath -> CapturedWorldSources -> Set.Set String
  -> (WorldMaterialization -> IO result) -> IO result
materializeWorldSourcesWithRelease release parent sources hints publish = mask $ \restore -> do
  directory <- mkdtemp (parent </> "world.XXXXXX")
  built <- newIORef Nothing
  completed <- captureCompletion $ do
    materialized <- restore (build directory)
    writeIORef built (Just materialized)
    publish materialized
  case completionResult completed of
    BodySucceeded _ -> finishCompletion completed
    _ -> do
      materialized <- readIORef built
      failures <- attemptReleases [(CompilerScopeRestore,
        maybe (removeDirectoryRecursive directory) release materialized)]
      finishCompletion (appendCleanupFailures completed failures)
  where
    build directory = do
      let products = directory </> "products"
      createDirectory products
      let domain = worldSourceDomainSha256 sources
          label i = "/__tidepool_world__" </> hexBytes domain </> show (i :: Int)
      namespace <- either fail pure (WS.worldSources domain
        [(label i,worldSourceFiles root) | (i,root) <- zip [0..] (worldSourceRoots sources)])
      lease <- WorldBackingLease <$> newIORef (WorldBackingLive 1)
      headers <- WG.newWorldSourceHeaders
      evaluate (WorldMaterialization directory products namespace hints lease headers Nothing)

worldGraph :: String -> WorldSourceHeaders -> WG.WorldSourceGraph
worldGraph prefix inputs = WG.WorldSourceGraph
  { WG.resolveWorldSource = \name boot ->
      case WS.lookupModule namespace (moduleNameString name) (boot == IsBoot) of
        WS.Present file -> pure (Just (WS.sourceLabel file,WS.sourceBytes file,WS.sourceFingerprint file))
        WS.Absent -> pure Nothing
        WS.Unavailable -> throwIO (WorldInputsFailure WorldInputsUnavailable
          ("inaccessible World module " ++ moduleNameString name))
        WS.Outside -> throwIO WorldCellCorrupt
  , WG.worldSourceCandidates = WS.moduleCandidates namespace . moduleNameString
  , WG.checkWorldSourceFlags = \path admitted effective -> do
      when (takeExtension path `elem` [".lhs",".lhs-boot",".lhsig"])
        (throwIO (WorldModulePolicyFailure path WorldLiterateSource))
      when (xopt LangExt.Cpp effective || gopt Opt_Pp effective)
        (throwIO (WorldModulePolicyFailure path WorldPreprocessing))
      requireWorldHeaderPolicy WorldAfterFileArguments path admitted effective
  , WG.worldSourceHeaders = worldHeaderTable inputs
  , WG.worldHeaderPrefix = prefix
  }
  where namespace = worldNamespace inputs

-- Only a closed, ordinary source graph has the same domain at admission and
-- completion. Import discovery may have selected more primary owners after
-- downsweep, including owners reached solely through support imports.
plainWorldSources :: WorldSourceInputBasis -> Bool
plainWorldSources inputs =
  null (worldImportEntries imports) && Map.null (worldImportCandidates imports)
    && null (worldImportValidatedSources imports) && Map.null prefix
  where
    imports = wsibImports inputs
    WorldPrefixLexicalOwners prefix = wsibPrefix inputs

driverImports :: ModSummary -> [(PkgQual,ModuleName)]
driverImports summary = [(q,unLoc name) | (q,name) <- ms_textual_imps summary]

-- Issued from the actual completed observation. Never project the driver's
-- own name into a retained source, resolution, or support import.
detachDriverLayout :: RetainedContext -> Map.Map HomeDependency HomeDependencyDigest
  -> ModSummary -> SourceGraphObservation -> Maybe DriverLayout
detachDriverLayout retainedPolicies digests target (SourceGraphObservation graph evidence _) = do
  path <- ml_hs_file (ms_location target)
  [_] <- pure [row | row <- dependencySources evidence, dependencySourcePath row == path]
  let imports = driverImports target
      summaries = [summary | ModuleNode _ summary <- mgModSummaries' graph]
      support = [node | node@(ModuleNode _ summary) <- mgModSummaries' graph,ms_mod summary /= owner]
      -- The memo graph uses textual dependencies before package
      -- discrimination. Exclude collisions with every spelling, even the
      -- negative HOME probes and imports qualified to other packages.
      occupied = Set.fromList (map ms_mod_name members ++
        [unLoc name | summary <- summaries, (_,name) <- ms_textual_imps summary])
      members = [summary | ModuleNode _ summary <- support]
      policies = Map.fromList [(ms_mod summary,moduleUnfoldingPolicyFor (ms_mod summary) retainedPolicies)
        | summary <- members]
      supportDigests = Map.delete (HomeDependency (ms_mod_name target) OrdinaryHomeSource) digests
      selected = zip summaries (dependencyModules evidence)
      owner = ms_mod target
      rows = sortOn fst [(mkNodeKey (ModuleNode [] summary),node)
        | (summary,node) <- selected,ms_mod summary /= owner]
      retained = evidence
        { dependencySources = filter ((/= path) . dependencySourcePath) (dependencySources evidence)
        , dependencyModules = map snd rows }
  [driver] <- pure [node | (summary,node) <- selected,ms_mod summary == owner]
  edges <- driverEdges support target
  guard (ms_mod_name target `Set.notMember` occupied
    && all (isNothing . parseSessionModule . moduleNameString . ms_mod_name) members
    && Map.size supportDigests == length members)
  guard (dependencyModuleSource driver == path
    && length summaries == length (dependencyModules evidence)
    && length summaries == length (dependencySources evidence)
    && not (any ((== Just path) . dependencyResolutionSelected) (dependencyResolutions evidence)))
  let detached = foldr (\(q,name) rest -> q `seq` name `seq` rest) () imports
      detachedKeys = Map.foldrWithKey (\(HomeDependency name kind) digest rest ->
        name `seq` kind `seq` digest `seq` rest) () supportDigests
  -- Force the original rows before separating the driver's edges, then
  -- force the two new spines. No selector thunk may keep a summary alive.
  dependencyEvidenceCharge evidence `seq` length (dependencySources retained) `seq`
    foldr seq () (dependencyModules retained) `seq` detached `seq`
    detachedKeys `seq` foldr seq () edges `seq`
    pure $! DriverLayout imports edges occupied (dependencyModuleImports driver) retained policies supportDigests

observeWorldDriver :: SourceInputs -> FilePath -> ModSummary -> ModuleGraph -> DriverLayout
  -> IO SourceGraphObservation
observeWorldDriver inputs path target graph layout = do
  (captured,complete) <- captureDependencySources inputs
    (mkModuleGraph [ModuleNode [] target])
  generated <- case captured of
    [row] | complete, dependencySourcePath row == path -> pure row
    _ -> throwIO InterfaceSourceObservationIncomplete
  let imports = layoutImportEvidence layout
      support = layoutDependencies layout
      owner = ms_mod target
      node = DependencyModule (unitString (moduleUnit owner)) (moduleNameString (moduleName owner))
        False path imports ProductInterfaceOnly
      index = length (takeWhile ((/= mkNodeKey (ModuleNode [] target)) . mkNodeKey) (mgModSummaries' graph))
      (before,after) = splitAt index (dependencyModules support)
      evidence = support
        { dependencySources = insertBy (\a b -> compare (dependencySourcePath a) (dependencySourcePath b))
            generated (dependencySources support)
        , dependencyModules = before ++ node : after }
  pure (SourceGraphObservation graph evidence (mutableSources inputs [generated]))

-- A driver may publish support only for a closed set of captured ordinary
-- files. Force the detached owner names now so no thunk pins a driver graph.
stageWorldSupport :: Maybe WorldSourceHeaders -> Maybe WorldSourceInputBasis -> ModSummary -> ModuleGraph
  -> Maybe DriverLayout -> IO ()
stageWorldSupport (Just basis) (Just inputs) driver graph layout
  | Just (WorldSupportAttempt _ _ _ output) <- worldSupportAttempt basis
  , Just headers <- worldHeaderTable basis = do
      let target = ms_mod driver
          nodes = mgModSummaries' graph
          members = [node | node@(ModuleNode _ summary) <- nodes, ms_mod summary /= target]
          names = Map.fromList [(mkNodeKey node,ms_mod_name summary) | node@(ModuleNode _ summary) <- members]
          -- A borrowed qualification may have excluded lexical bindings.
          -- Never lend that omission to a driver where HOME would win.
          owners = Set.fromList (Map.elems names)
          omitted = Set.fromList [unLoc name | ModuleNode _ summary <- members
            , (qualifier,name) <- ms_textual_imps summary
            , case qualifier of OtherPkg _ -> False; _ -> True
            , unLoc name `Set.notMember` owners]
          absent name = case WS.lookupModule (worldNamespace basis) (moduleNameString name) False of
            WS.Absent -> True
            _ -> False
          detach (ModuleNode edges summary)
            | all (`Map.member` names) edges = do
                detached <- WG.detachWorldSummary headers summary
                pure $! WorldSupportNode edges <$> detached
          detach _ = pure Nothing
          selectedHomes = do
            [batch] <- pure (worldImportValidatedSources (wsibImports inputs))
            homes <- validatedReusableHomes batch <|> case wsibDeclarations inputs of
              declaration:_ -> verifiedWorldDeclarationSourceHomes declaration
              [] -> Nothing
            let keys = Map.keysSet (validatedOriginalSourceModules batch)
                homeKeys = Set.fromList [(exactUnit artifact,exactModule artifact)
                  | (artifact,_) <- hydratedInterfaceProducts homes]
            guard (keys == homeKeys && Set.map (mkModuleName . snd) keys == owners
              && all (worldHasSelectedSource (wsibFacts inputs)) keys)
            either (const Nothing) (const (Just homes)) (hydratedClosureAsCapturedInputs homes)
      when (not (null members) && length nodes == length members + 1 && length members == Map.size names
          && all absent omitted) $ do
        support <- sequence <$> mapM detach members
        forM_ support $ \rows -> do
          let selected = SelectedWorldSupport (worldHeaderPolicy basis) owners rows selectedHomes layout
          selected `seq` writeIORef output (Just selected)
stageWorldSupport _ _ _ _ _ = pure ()

-- Source, package configuration and all negative HOME lookups are sealed by
-- the same closed worker policy. Only locations depend on the new operation.
eligibleWorldSupport :: WorldSourceHeaders -> [ModuleName] -> [ModuleName] -> Set.Set ModuleName -> Bool
eligibleWorldSupport basis required excluded owners =
  WS.sourceDomain (worldNamespace basis) == domain
  && all (`Set.member` owners) required && all (`Set.notMember` owners) excluded
  where WorldDependencyPolicy _ _ _ domain = worldHeaderPolicy basis

selectedWorldGraph :: Maybe WorldSourceHeaders -> [ModuleName] -> Ghc (Maybe (ModuleGraph,Maybe DriverLayout))
selectedWorldGraph (Just basis) excluded
  | Just (WorldSupportAttempt _ required (Just (SelectedWorldSupport issued owners rows _ layout)) _) <- worldSupportAttempt basis
  , issued == worldHeaderPolicy basis
  , isJust (worldHeaderTable basis)
  , eligibleWorldSupport basis required excluded owners = do
      env <- getSession
      pure $ Just (bindWorldGraph env rows,layout)
selectedWorldGraph _ _ = pure Nothing

bindWorldGraph :: HscEnv -> [WorldSupportNode] -> ModuleGraph
bindWorldGraph env rows = mkModuleGraph
  [ModuleNode edges (WG.bindWorldSummary env summary) | WorldSupportNode edges summary <- rows]

wholeGraphDiagnostics :: DynFlags -> Bool
wholeGraphDiagnostics flags = wopt Opt_WarnMissingHomeModules flags || wopt Opt_WarnUnusedPackages flags
  || not (Set.null (hiddenModules flags) && null (reexportedModules flags))

-- Lend only this operation's canonical qualification. A warning-bearing
-- FileArgs result must run again under the driver's diagnostic hooks.
qualifiedDriverGraph :: Maybe WorldSourceHeaders -> WorldImportBasis -> [ModuleName] -> IO (Maybe ModuleGraph)
qualifiedDriverGraph (Just inputs) basis required
  | Just headers <- worldHeaderTable inputs
  , [batch] <- worldImportValidatedSources basis = do
      let graph = validatedOriginalGraph batch
          nodes = mgModSummaries' graph
          validated = validatedOriginalSourceModules batch
          eligible (ModuleNode _ summary)
            | ms_hsc_src summary == HsSrcFile
            , null (ms_srcimps summary), isJust (ms_hspp_buf summary)
            , null (importPaths (ms_hspp_opts summary))
            , let owner = ms_mod summary
            , Map.member (unitString (moduleUnit owner),moduleNameString (moduleName owner)) validated =
                WG.cleanWorldSourceSummary headers summary
          eligible _ = pure False
      clean <- and <$> mapM eligible nodes
      pure $ do
        guard (not (null nodes) && length nodes == Map.size validated && clean)
        let names = Set.fromList [ms_mod_name summary | ModuleNode _ summary <- nodes]
        guard (all (`Set.member` names) required)
        pure graph
qualifiedDriverGraph _ _ _ = pure Nothing

-- GHC omits edges to excluded modules. Reconnect only a singleton driver
-- whose actual ordinary imports reach exactly the qualified closure. Retain
-- GHC's dependency order and its NodeKey ordering of the downsweep graph.
driverEdges :: [ModuleGraphNode] -> ModSummary -> Maybe [NodeKey]
driverEdges nodes summary = do
  let target = ModuleNode [] summary
      edges = Map.fromList [(mkNodeKey node, Set.fromList (nodeDependencies False node)) | node <- nodes]
      imports = filter (`Map.member` edges) (sourceImportNodeKeys summary)
      shadowsTarget (ModuleNode _ source) = mkNodeKey target `elem` sourceImportNodeKeys source
      shadowsTarget _ = False
  guard (ms_hsc_src summary == HsSrcFile && null (ms_srcimps summary)
    && Map.notMember (mkNodeKey target) edges && not (any shadowsTarget nodes)
    && dependencyClosure edges (Set.fromList imports) == Map.keysSet edges)
  pure imports

-- Identical qualified edges into the same closed support still reach the
-- same owners. A new driver name must not shadow any of their imports.
-- installWorldDriverGraph subsequently checks each actual HOME resolution.
joinQualifiedDriver :: ModuleGraph -> Maybe DriverLayout -> ModuleGraph
  -> Maybe (ModuleGraph,Maybe DriverLayout)
joinQualifiedDriver support offered driver = do
  [ModuleNode [] summary] <- pure (mgModSummaries' driver)
  let nodes = mgModSummaries' support
      retained = do
        layout <- offered
        guard (ms_hsc_src summary == HsSrcFile && null (ms_srcimps summary)
          && ms_mod_name summary `Set.notMember` layoutOccupiedNames layout
          && driverImports summary == layoutDriverImports layout)
        pure layout
  imports <- maybe (driverEdges nodes summary) (pure . layoutDriverEdges) retained
  pure (mkModuleGraph (sortOn mkNodeKey (ModuleNode imports summary : nodes)),retained)

-- Captured summaries already use logical coordinates. Ordinary and generated
-- files still enter through GHC's preprocessing pipeline.
stabilizeSourceLocations :: (FilePath -> Bool) -> ModuleGraph -> Ghc ModuleGraph
stabilizeSourceLocations captured graph = do
  environment <- getSession
  let admittedWays = packageInterfaceWays (hsc_dflags environment)
  nodes <- forM (mgModSummaries' graph) $ \node -> case node of
    ModuleNode edges summary -> case ml_hs_file (ms_location summary) of
      Nothing -> pure node
      Just physical | captured physical -> do
        when (isNothing (ms_hspp_buf summary)) (liftIO (throwIO WorldCellCorrupt))
        pure node
      Just physical -> do
        -- Finite source admission also shares the compiler's package state.
        -- Downsweep resolved imports under the HOME flags. Make would read
        -- those interfaces under the module's own flags.
        unless (packageInterfaceWays (ms_hspp_opts summary) == admittedWays) $
          liftIO (throwIO (SourceRejection ("file options in " ++ physical
            ++ " select a different GHC package interface profile")))
        buffer <- maybe (liftIO (hGetStringBuffer (ms_hspp_file summary))) pure (ms_hspp_buf summary)
        let owner = ms_mod summary
            logical = WG.homeSourceCoordinate owner physical
        -- Downsweep's header spans use the original parser coordinates. Parse
        -- the same immutable buffer under the new coordinates, preserving LINE
        -- and CPP markers, then require the same ordered qualified import edges.
        -- A filename-only rewrite would also alter explicit authored locations.
        let parserOptions = initParserOpts (ms_hspp_opts summary)
            preludeEnabled = xopt LangExt.ImplicitPrelude (ms_hspp_opts summary)
        (sourceImports,ordinaryImports,_,parsedName) <- liftIO
          (getImports parserOptions preludeEnabled buffer logical logical)
          >>= either (liftIO . throwErrors . fmap GhcPsMessage) pure
        let resolved = map (\(qualifier, name) ->
              (renameRawPkgQual (hsc_unit_env environment) (unLoc name) qualifier, name))
            sources = resolved sourceImports
            ordinary = resolved ordinaryImports
            sameEdges before after = map (\(qualifier,name) -> (qualifier,unLoc name)) before
              == map (\(qualifier,name) -> (qualifier,unLoc name)) after
        unless (unLoc parsedName == ms_mod_name summary
            && sameEdges (ms_srcimps summary) sources
            && sameEdges (ms_textual_imps summary) ordinary) $
          liftIO (throwIO (ExecutionSourceIncomplete
            (unitString (moduleUnit owner),moduleNameString (moduleName owner))))
        pure (ModuleNode edges summary
          {ms_hspp_file=logical,ms_hspp_buf=Just buffer,ms_parsed_mod=Nothing
          ,ms_srcimps=sources,ms_textual_imps=ordinary})
    _ -> pure node
  let stable = mkModuleGraph nodes
  _ <- liftIO (sourceLocationMap stable)
  current <- getSession
  setSession current {hsc_mod_graph=stable}
  pure stable

-- This map is issued from the selected graph, not reconstructed from module
-- names by diagnostic consumers. Distinct physical owners cannot share a key.
sourceLocationMap :: ModuleGraph -> IO (Map.Map FilePath FilePath)
sourceLocationMap graph = foldM add Map.empty
  [summary | ModuleNode _ summary <- mgModSummaries' graph]
  where
    add locations summary = case ml_hs_file (ms_location summary) of
      Nothing -> pure locations
      Just physical -> case Map.lookup (ms_hspp_file summary) locations of
        Just previous | previous /= physical -> throwIO (ExecutionSourceIncomplete
          (unitString (moduleUnit (ms_mod summary)),moduleNameString (ms_mod_name summary)))
        _ -> pure (Map.insert (ms_hspp_file summary) physical locations)

-- This path starts from captured source selection, never the universe's most
-- recent HPT or a raw-custody module inventory. The universe supplies only its
-- fixed package/NameCache/interpreter owners to the private operation.
runWorldPublicModule :: Maybe CompilerProducerIdentity -> CompilerUniverse -> HscEnv -> Bool
  -> HeldCompilerWorld -> CompilerExecutionGrant -> CompilerExecutor -> WorldPublicQuestion -> Ghc BS.ByteString
runWorldPublicModule producer universe baseEnv timing
    (HeldCompilerWorld facts _ (WorldMaterialization
      {worldProductDirectory=products,worldMaterializationSources=namespace,worldSourceHints=sourceHints
      ,worldBackingHeaders=headers}) preparedRef) grant executor question =
  handleWorldQueryFailure facts question $ do
    requested <- case structuredScope (publicQuestionInspection question) of
      StructuredPublicModule name | not (isReservedSessionModuleName name) -> pure name
      _ -> liftIO (throwIO WorldQueryUnsupported)
    prepared@(WorldPreparedModules table receipts dependencies demandScope support) <- liftIO (readIORef preparedRef)
    borrowed <- liftIO (forkExactContextWithPackageFacts (universePackageFinder universe) (universeBootEnvironment universe))
    let flags = (hsc_dflags baseEnv) {importPaths=[],workingDirectory=Nothing}
        fresh = (hscUpdateHPT (const table) (hscUpdateFlags (const flags) borrowed))
          {hsc_hooks=hsc_hooks baseEnv,hsc_logger=hsc_logger baseEnv,hsc_targets=[]}
    setSession fresh
    resolved <- case WS.lookupModule namespace requested False of
      WS.Outside -> liftIO (throwIO WorldQueryUnsupported)
      WS.Unavailable -> liftIO (throwIO WorldQueryUnavailable)
      WS.Present source | takeExtension (WS.sourceRelative source) `elem` [".hsig",".lhsig"] ->
        liftIO (throwIO WorldQueryUnsupported)
      WS.Present source ->
        case lookupHpt table (mkModuleName requested) of
          Just home -> do
            let owner = mi_module (hm_iface home)
            case Map.lookup owner receipts of
              Just selected | sameWorldSource source selected -> pure (Just (owner,prepared))
              _ -> liftIO (throwIO WorldQueryCorrupt)
          Nothing -> do
            -- A cold demand checks the real module and its transitive source
            -- closure. Historical memo/candidate/home alternatives are absent.
            compileEnv <- liftIO (forkExactContextWithPackageFacts (universePackageFinder universe) (universeBootEnvironment universe))
            -- This metadata route retains the actual in-memory HMI. No lazy
            -- realization may depend on a generated home interface file.
            let compileFlags = foldl' gopt_unset ((hsc_dflags baseEnv)
                  {importPaths=[],workingDirectory=Nothing,hiDir=Just products,objectDir=Just products})
                  [Opt_WriteInterface,Opt_WriteIfSimplifiedCore]
            setSession ((hscUpdateHPT (const emptyHomePackageTable)
              (hscUpdateFlags (const compileFlags) compileEnv))
                {hsc_hooks=hsc_hooks baseEnv,hsc_logger=hsc_logger baseEnv,hsc_targets=[]})
            policy <- liftIO (worldDependencyPolicy universe facts)
            variant <- liftIO (normalVariant GeneralCompile)
            cache <- liftIO newIfaceCache
            memo <- liftIO (newIORef Map.empty)
            interpreterAttempt <- liftIO (newIORef InterpreterConfirmed)
            identity <- liftIO newTimingRequestIdentity
            start <- monotonicTime
            resources <- beginResourceTiming timing
            let cycle = TransactionCycle cache memo Nothing Map.empty Map.empty noWorldCanonicalRecovery
                  (const (selectRecoveryWorkspace timing baseEnv (universeRecovery universe) []))
                  (universeInterpreter universe) (universePackageFinder universe) interpreterAttempt
            CheckedPublicModuleResult target compiled evidence _ <- runCompileCycle
              (WithCompilerExecution grant executor CheckedPublicModule) cycle (retainedContext Set.empty)
              Nothing timing identity start resources variant
                {pvCompilerProducer=producer,pvSourceRoute=PublicRoute (WorldSourceHeaders namespace (Just headers) Nothing policy
                    (servicePackageSource (universePackageAssociation universe)))} (WS.sourceLabel source)
            selected <- liftIO (validateWorldHomeEvidence namespace compiled evidence)
            let owner = mi_module (hm_iface target)
            unless (moduleNameString (moduleName owner) == requested
                && maybe False (sameWorldSource source) (Map.lookup owner selected))
              (liftIO (throwIO WorldQueryCorrupt))
            let combined = foldl' (\homes home -> addToHpt homes (moduleName (mi_module (hm_iface home))) home)
                  table (eltsHpt compiled)
                completed = WorldPreparedModules combined (Map.union selected receipts) dependencies demandScope support
            pure (Just (owner,completed))
      WS.Absent -> do
        -- A known source name without a captured finder-representable path
        -- cannot become a package answer or an asserted closed-domain miss.
        when (Set.member requested sourceHints) (liftIO (throwIO WorldQueryUnavailable))
        env <- getSession
        found <- liftIO (findImportedModule env (mkModuleName requested) NoPkgQual)
        case found of
          Found _ owner | not (isHomeUnit (hsc_home_unit env) (moduleUnit owner)) -> pure (Just (owner,prepared))
          result | isCleanModuleLookupMiss result -> pure Nothing
          _ -> liftIO (throwIO WorldQueryUnavailable)
    case resolved of
      Nothing -> pure (encodeWorldQueryResult facts question WorldAbsent Nothing
        (encodeInspectionResults [InspectionStructuredError (StructuredUnknownModule requested)]))
      Just (owner,completed@(WorldPreparedModules selected selectedReceipts _ _ _)) -> do
        -- Restore a fresh mutable context around exactly this realization's
        -- selected immutable HPT. No expression/checking target is fabricated.
        current <- getSession
        setSession ((hscUpdateHPT (const selected) (hscUpdateFlags (const flags) current))
          {hsc_targets=[],hsc_mod_graph=hsc_mod_graph baseEnv})
        information <- getModuleInfo owner >>= maybe (liftIO (throwIO WorldQueryUnavailable)) pure
        (answer,definition) <- inspectPublicModuleExports (publicQuestionIsType question)
          (publicQuestionInspection question) (modInfoExports information)
        env <- getSession
        queried <- liftIO (worldModuleReceipt env selectedReceipts owner)
        defining <- liftIO (traverse (worldModuleReceipt env selectedReceipts) definition)
        let bytes = encodeWorldQueryResult facts question (WorldResolved queried) defining (encodeInspectionResults [answer])
        -- Publication follows all source/provenance checks and actual rendering.
        -- A failed attempt leaves the prior same-world realization intact.
        _ <- liftIO (evaluate (BS.length bytes))
        liftIO (writeIORef preparedRef completed)
        pure bytes

sameWorldSource :: WS.WorldSource -> WS.WorldSource -> Bool
sameWorldSource source other =
  WS.sourceOrdinal source == WS.sourceOrdinal other
    && WS.sourceRelative source == WS.sourceRelative other
    && WS.sourceDigest source == WS.sourceDigest other

validateWorldHomeEvidence :: WS.WorldSources -> HomePackageTable -> DependencyEvidence
  -> IO (Map.Map Module WS.WorldSource)
validateWorldHomeEvidence namespace table evidence = do
  unless (dependencyCacheSafe evidence && dependencySelectionComplete evidence)
    (throwIO WorldQueryUnsupported)
  unless (WS.verifySources namespace (dependencySources evidence) == Right ()
      && WS.verifyResolutions namespace (dependencyResolutions evidence) == Right ())
    (throwIO WorldQueryCorrupt)
  pairs <- forM (eltsHpt table) $ \home -> do
    let owner = mi_module (hm_iface home)
    case [source | node <- dependencyModules evidence, not (dependencyModuleBoot node)
      , dependencyModuleUnit node == unitString (moduleUnit owner)
      , dependencyModuleName node == moduleNameString (moduleName owner)
      , Just source <- [WS.lookupSource namespace (dependencyModuleSource node)]] of
      [source] -> pure (owner,source)
      _ -> throwIO WorldQueryCorrupt
  pure (Map.fromList pairs)

data WorldModuleReceipt = WorldModuleReceipt Module (Maybe WS.WorldSource)
data WorldResolution = WorldResolved WorldModuleReceipt | WorldAbsent | WorldRejected WorldQueryFailure

worldModuleReceipt :: HscEnv -> Map.Map Module WS.WorldSource -> Module -> IO WorldModuleReceipt
worldModuleReceipt env selected owner
  | isReservedSessionModuleName (moduleNameString (moduleName owner)) = throwIO WorldQueryUnsupported
  | Just source <- Map.lookup owner selected = pure (WorldModuleReceipt owner (Just source))
  | isHomeUnit (hsc_home_unit env) (moduleUnit owner) = throwIO WorldQueryCorrupt
  | otherwise = pure (WorldModuleReceipt owner Nothing)

handleWorldQueryFailure :: WorldInputFacts -> WorldPublicQuestion -> Ghc BS.ByteString -> Ghc BS.ByteString
handleWorldQueryFailure facts question action = reifyGhc $ \session ->
  let reject cause = pure (encodeWorldQueryResult facts question (WorldRejected cause) Nothing BS.empty)
  in reflectGhc action session
    `catch` (\(failure :: WorldQueryFailure) -> reject failure)
    `catch` (\(_failure :: WorldModulePolicyFailure) -> reject WorldQueryUnsupported)
    `catch` (\(_failure :: IOException) -> reject WorldQueryUnavailable)

encodeWorldQueryResult :: WorldInputFacts -> WorldPublicQuestion -> WorldResolution
  -> Maybe WorldModuleReceipt -> BS.ByteString -> BS.ByteString
encodeWorldQueryResult facts question resolution defining payload =
  let body = toStrictByteString (WorldEncoding.encodeListLen 8 <> WorldEncoding.encodeWord 1
        <> WorldEncoding.encodeBytes (worldInputsIdentityBytes facts)
        <> WorldEncoding.encodeWord (if not (publicQuestionIsType question) then 0 else 1)
        <> word requested <> encodeWorldQuestion (publicQuestionInspection question) <> encodeResolution resolution
        <> maybe WorldEncoding.encodeNull encodeReceipt defining <> WorldEncoding.encodeBytes payload)
  in frameWorldQuery body
  where
    requested = case structuredScope (publicQuestionInspection question) of StructuredPublicModule name -> name; _ -> ""
    word = WorldEncoding.encodeString . Text.pack
    encodeResolution (WorldResolved receipt) = encodeReceiptWith "resolved" receipt
    encodeResolution WorldAbsent = WorldEncoding.encodeListLen 4 <> word "absent" <> word requested
      <> WorldEncoding.encodeBytes (worldSourceDomainSha256 (worldInputsSources facts))
      <> WorldEncoding.encodeBytes (worldInputsProfile facts)
    encodeResolution (WorldRejected cause) = WorldEncoding.encodeListLen 2 <> word "rejected"
      <> WorldEncoding.encodeWord (case cause of WorldQueryUnsupported -> 0; WorldQueryUnavailable -> 1; WorldQueryCorrupt -> 2)
    encodeReceipt = encodeReceiptWith "resolved"
    encodeReceiptWith tag (WorldModuleReceipt owner source) = WorldEncoding.encodeListLen 4 <> word tag
      <> word (unitString (moduleUnit owner)) <> word (moduleNameString (moduleName owner)) <> origin source
    origin Nothing = WorldEncoding.encodeListLen 2 <> word "package" <> WorldEncoding.encodeBytes (worldInputsProfile facts)
    origin (Just source) = WorldEncoding.encodeListLen 4 <> word "home"
      <> WorldEncoding.encodeInt (WS.sourceOrdinal source) <> word (WS.sourceRelative source)
      <> WorldEncoding.encodeBytes (WS.sourceDigest source)

-- A missing scope hold is a typed refusal; it does not fabricate world facts
-- or turn failure to acquire a world into a closed module absence.
encodeUnavailableWorldQuery :: WorldQueryRequest -> BS.ByteString
encodeUnavailableWorldQuery request = case worldQueryQuestion request of
  WorldPublicModuleQuery question -> frameWorldQuery $ toStrictByteString $
    WorldEncoding.encodeListLen 8 <> WorldEncoding.encodeWord 1
      <> WorldEncoding.encodeBytes root
      <> WorldEncoding.encodeWord (if publicQuestionIsType question then 1 else 0)
      <> WorldEncoding.encodeString (Text.pack requested)
      <> encodeWorldQuestion (publicQuestionInspection question)
      <> WorldEncoding.encodeListLen 2 <> WorldEncoding.encodeString "rejected" <> WorldEncoding.encodeWord 1
      <> WorldEncoding.encodeNull <> WorldEncoding.encodeBytes BS.empty
    where requested = case structuredScope (publicQuestionInspection question) of
            StructuredPublicModule name -> name
            StructuredCurrentScope -> ""
  WorldScopedQuery query -> encodeWorldObservationResult root query (Left WorldQueryUnavailable)
  where root = worldIdentityBytes (worldQueryIdentity request)

worldIdentityBytes :: String -> BS.ByteString
worldIdentityBytes = BS.pack . pairs
  where
    pairs [] = []
    pairs (a:b:rest) = fromIntegral (16 * digitToInt a + digitToInt b) : pairs rest
    pairs _ = []

observationProvenance :: WorldObservationQuery -> InspectionProvenance
observationProvenance query = case query of
  WorldObservationInfo question -> structuredProvenance question
  WorldObservationType question -> structuredProvenance question
  WorldObservationRowFit question _ -> structuredProvenance question
  WorldObservationExpression provenance _ -> provenance
  WorldObservationTypeSearch provenance _ _ -> provenance

encodeWorldObservationResult :: BS.ByteString -> WorldObservationQuery -> Either WorldQueryFailure BS.ByteString -> BS.ByteString
encodeWorldObservationResult root query outcome = frameWorldQuery $ toStrictByteString $
  WorldEncoding.encodeListLen 5 <> WorldEncoding.encodeWord 2 <> WorldEncoding.encodeBytes root
    <> WorldEncoding.encodeListLen 2 <> WorldEncoding.encodeWord64 (inspectionGeneration provenance)
    <> word (inspectionFingerprint provenance) <> echo query <> result outcome
  where
    provenance = observationProvenance query
    word = WorldEncoding.encodeString . Text.pack
    name question = WorldEncoding.encodeWord (case structuredNamespace question of
      StructuredAnyName -> 0; StructuredValueName -> 1; StructuredTypeName -> 2
      StructuredConstructorName -> 3; StructuredFieldName -> 4) <> word (structuredName question)
    echo question = case question of
      WorldObservationInfo operand -> WorldEncoding.encodeListLen 3 <> WorldEncoding.encodeWord 2 <> name operand
      WorldObservationType operand -> WorldEncoding.encodeListLen 3 <> WorldEncoding.encodeWord 3 <> name operand
      WorldObservationRowFit operand owner -> WorldEncoding.encodeListLen 4 <> WorldEncoding.encodeWord 4 <> name operand <> word owner
      WorldObservationExpression _ expression -> WorldEncoding.encodeListLen 2 <> WorldEncoding.encodeWord 5 <> word expression
      WorldObservationTypeSearch _ expression limit -> WorldEncoding.encodeListLen 3 <> WorldEncoding.encodeWord 6 <> word expression <> WorldEncoding.encodeInt limit
    result (Right payload) = WorldEncoding.encodeListLen 2 <> word "answer" <> WorldEncoding.encodeBytes payload
    result (Left failure) = WorldEncoding.encodeListLen 2 <> word "rejected" <> WorldEncoding.encodeWord
      (case failure of WorldQueryUnsupported -> 0; WorldQueryUnavailable -> 1; WorldQueryCorrupt -> 2)

handleWorldObservationFailure :: WorldObservationQuery -> BS.ByteString -> Ghc BS.ByteString -> Ghc BS.ByteString
handleWorldObservationFailure query root action = reifyGhc $ \session ->
  let reject constructor detail cause = do
        _ <- trySynchronous $ do
          logger <- readLogger "compiler.world.observation"
          logEvent logger LogWarn "query_rejected"
            [ ("phase", LogText "observation")
            , ("failure_constructor", LogText constructor)
            , ("detail", LogText detail)
            , ("generation", LogText (show (inspectionGeneration (observationProvenance query))))
            , ("fingerprint", LogText (inspectionFingerprint (observationProvenance query)))
            ]
        pure (encodeWorldObservationResult root query (Left cause))
  in (encodeWorldObservationResult root query . Right <$> reflectGhc action session)
    `catch` (\(failure :: WorldQueryFailure) -> reject "WorldQueryFailure" (show failure) failure)
    `catch` (\(failure :: WorldCellRefusal) -> reject "WorldCellRefusal" (show failure) (case failure of
      WorldCellUnavailable -> WorldQueryUnavailable
      WorldCellCorrupt -> WorldQueryCorrupt
      _ -> WorldQueryUnsupported))
    `catch` (\(failure :: WorldModulePolicyFailure) -> reject "WorldModulePolicyFailure" (show failure) WorldQueryUnsupported)
    `catch` (\(failure :: IOException) -> reject "IOException" (show failure) WorldQueryUnavailable)

-- Correlation belongs to the exact request, including refused or absent
-- queries whose inspection payload cannot supply a successful name receipt.
encodeWorldQuestion :: StructuredInspection -> WorldEncoding.Encoding
encodeWorldQuestion question = WorldEncoding.encodeListLen 4
  <> WorldEncoding.encodeWord (case structuredNamespace question of
    StructuredAnyName -> 0
    StructuredValueName -> 1
    StructuredTypeName -> 2
    StructuredConstructorName -> 3
    StructuredFieldName -> 4)
  <> WorldEncoding.encodeString (Text.pack (structuredName question))
  <> WorldEncoding.encodeWord64 (inspectionGeneration (structuredProvenance question))
  <> WorldEncoding.encodeString (Text.pack (inspectionFingerprint (structuredProvenance question)))

frameWorldQuery :: BS.ByteString -> BS.ByteString
frameWorldQuery body
  | toInteger (BS.length body) > 4294967295 = throw WorldQueryCorrupt
  | otherwise = "TPWQ0002"
      <> BS.pack [fromIntegral (BS.length body `div` (256 ^ power)) | power <- [0..3 :: Int]] <> body


-- Issuance consumes projected syntax only. Preparation rebuilds that syntax
-- from the current held World before accepting the plan across END.
newtype HeldWorldCellPlan = HeldWorldCellPlan CellSourcePlan

heldWorldCellSyntax :: WorldInputFacts -> WorldCellSyntax
heldWorldCellSyntax facts =
  let lexical = worldInputsLexicalSurface facts
  in WorldCellSyntax (worldLexicalImportLines lexical)
       (exactModule . worldDeclarationInterface <$> worldLexicalDeclaration lexical)

-- A resident submits one row. All row-dependent defaults and signatures
-- come from this same input, including when planning and checking move workers.
cellEnvironmentSource :: WorldCellRecipe -> String
cellEnvironmentSource (WorldCellRecipe _ template) = template
cellEnvironmentSource (ResidentWorldCell _ header row) = unlines
  [ header
  , "__tidepoolInEffectRow :: Eff " ++ row ++ " value -> Eff " ++ row ++ " value"
  , "__tidepoolInEffectRow = id"
  , "default Applicative (Eff " ++ row ++ ")"
  , "default Monad (Eff " ++ row ++ ")"
  ]

-- Issuance and recovery use one constructor. A live handoff is a candidate
-- for the exact same compiler inputs, never authority for the receiving
-- World's scope, operand or reserved slots.
data PlanBasis = PlanBasis !BS.ByteString !BS.ByteString !(Maybe BS.ByteString)
  !WorldCellSyntax !WorldCellRecipe
  deriving (Eq)

data PlannedSyntax = PlannedSyntax !PlanBasis !BS.ByteString !CellSourcePlan ![LocatedImport]

takePlannedSyntax :: IORef (Seq.Seq PlannedSyntax) -> BS.ByteString -> IO (Maybe PlannedSyntax)
takePlannedSyntax handoffs receipt = atomicModifyIORef' handoffs $ \plans ->
  case Seq.findIndexL (\(PlannedSyntax _ issued _ _) -> issued == receipt) plans of
    Nothing -> (plans,Nothing)
    Just index -> (Seq.deleteAt index plans,Just (Seq.index plans index))

issueCellSyntax :: DynFlags -> CompilerExecutor -> PlanBasis -> IO PlannedSyntax
issueCellSyntax flags executor basis@(PlanBasis identity producer operand syntax recipe) = do
  inherited <- worldCellInheritedImports flags syntax recipe
  plan <- analyzeOrderedCellWithImports inherited flags (cellEnvironmentSource recipe) (worldCellSource recipe)
    >>= either (throwIO . SourceRejection . renderCellSplitError) pure
  requireCompilerExecutorOpen executor
  let receipt = encodeWorldCellPlan identity producer recipe operand plan
  evaluate (PlannedSyntax basis receipt plan inherited)

operandSemanticIdentity :: WorldCellOperandRequest -> BS.ByteString
operandSemanticIdentity (WorldCellOperandRequest _ _ semantic) = semantic

encodeWorldCellPlan :: BS.ByteString -> BS.ByteString -> WorldCellRecipe
  -> Maybe BS.ByteString -> CellSourcePlan -> BS.ByteString
encodeWorldCellPlan identity producer recipe operand plan =
  let text = WorldEncoding.encodeString . Text.pack
      digest = SHA256.hash . TextEncoding.encodeUtf8 . Text.pack
      bindingForm item = case cellAnalysisBindingForm item of
        Just ActionBinding -> "action"
        Just LetBinding -> "let"
        Just RecursiveBinding -> "recursive"
        Nothing -> "none"
  in toStrictByteString (WorldEncoding.encodeListLen 8 <> text "TPCELLPLAN10"
    <> WorldEncoding.encodeBytes identity
    <> WorldEncoding.encodeBytes producer
    <> WorldEncoding.encodeBytes (digest (worldCellSource recipe))
    <> WorldEncoding.encodeBytes (SHA256.hash (encodeWorldEnvironment recipe))
    <> WorldEncoding.encodeBytes (encodeCellOut plan [] [] "")
    <> WorldEncoding.encodeListLen (fromIntegral (length (cellPlanItems plan)))
    <> foldMap (text . bindingForm) (cellPlanItems plan)
    <> maybe WorldEncoding.encodeNull WorldEncoding.encodeBytes operand)

data WorldCellRefusal = WorldCellUnsupported | WorldCellUnavailable | WorldCellCorrupt
  deriving (Eq, Show)
instance Exception WorldCellRefusal

validateHeldWorldCell :: WorldCellPrepareRequest -> PlannedSyntax
  -> Either WorldCellRefusal (HeldWorldCellPlan,[LocatedImport])
validateHeldWorldCell question (PlannedSyntax _ receipt plan inherited) =
  let slots = worldCellPrepareSlots question
      matches (ordinal,slot) (index,item) = ordinal == fromIntegral index && case (sbKind (cellAnalysisVerdict item),slot) of
        (KDecl,PlannedPrologue _) -> index == 0 && cellAnalysisPrologueOnly item
        (KDecl,PlannedDeclaration _) -> not (cellAnalysisPrologueOnly item)
        (KBind,PlannedBind _) -> True
        (KExpr,PlannedExpression) -> True
        _ -> False
      actual = zip [0..] (cellPlanItems plan)
  in if receipt /= worldCellPreparePlan question
      || length slots /= length actual || not (and (zipWith matches slots actual))
    then Left WorldCellCorrupt
    else Right (HeldWorldCellPlan plan,inherited)

-- Issued once after plan validation. Decodes and the sealed operand belong
-- to this live admission, including generated-instance retries.
data WorldCellAdmissionInputs = WorldCellAdmissionInputs !WorldInputReader !(Maybe WorldCellOperandInputs)

-- The local attempt borrows only fixed package state and captured source roots.
-- Its memo, home recovery and completed target remain with this completion;
-- nothing is published into the universe's source/original/recovery indexes.
data WorldSourceOperation result where
  WorldCellSource :: WorldCellPrepareRequest -> WorldCellAdmissionInputs
    -> WorldCellPrefix -> HeldWorldCellStage -> PipelineSelection checked -> Set.Set SymbolIdentity
    -> WorldSourceOperation (CompletedCompilerResult checked)
  WorldObservationSource :: IO () -> WorldObservationStage -> WorldSourceOperation BS.ByteString

worldCellInheritedImports :: DynFlags -> WorldCellSyntax -> WorldCellRecipe -> IO [LocatedImport]
worldCellInheritedImports flags (WorldCellSyntax imports facade) recipe = do
  lexical <- analyzeOrderedCellWithFlags flags (cellEnvironmentSource recipe) (unlines imports)
    >>= either (throwIO . SourceRejection . renderCellSplitError) pure
  let declaration = case facade of
        Nothing -> []
        Just name -> [LocatedImport (CellSourceSpan 1 1 1 1)
          ("import " ++ name) InheritedLexicalImport [mkModuleName name]]
  pure (map (\(LocatedImport span source _ namespaces) -> LocatedImport span source InheritedLexicalImport namespaces)
    (prologueImports (cellPlanPrologue lexical)) ++ declaration)

data WorldObservationStage = WorldObservationStage WorldObservationScaffold WorldObservationQuery
  CompilePurpose FilePath FilePath Int ObservationOperand [String] (SegmentDemandScope WorldDemandBinding)

-- The query's module identity depends on its actual lexical World, not a
-- random target path or one operand. Helpers therefore retain stable Names.
prepareWorldObservationStage :: CompilerUniverse -> HscEnv -> Bool -> HeldCompilerWorld
  -> WorldObservationQuery -> IO WorldObservationStage
prepareWorldObservationStage universe baseEnv timing
    world@(HeldCompilerWorld facts _ (WorldMaterialization {worldMaterializationKey=realization}) _) query = do
  scaffold <- maybe (throwIO WorldQueryUnsupported) pure
    (worldLexicalObservation (worldInputsLexicalSurface facts))
  let owner = generatedScaffoldModuleName ["held-world-observation-v1",worldInputsCompilerIdentity facts]
      directory = realization </> "observation"
      path = directory </> owner ++ ".hs"
      flags = heldWorldCellFlags baseEnv directory
      lexical = worldInputsLexicalSurface facts
      declarationImports = case worldLexicalDeclaration lexical of
        Nothing -> []
        Just declaration -> ["import " ++ exactModule (worldDeclarationInterface declaration)]
      imports = map ("import " ++) (worldObservationImports scaffold)
        ++ worldLexicalImportLines lexical ++ declarationImports
  createDirectoryIfMissing True directory
  protected <- either fail pure (replaceTemplateModuleHeader
    ("module " ++ owner ++ " where\n" ++ unlines imports) (worldObservationFragment scaffold))
  let inert = "(let observation = observation in observation)"
      indent = unlines . map ("  " ++) . lines
      typeProbeHeader = "\n__tidepool_type_search_query :: " :: String
      probes = case query of
        WorldObservationExpression _ expression ->
          "\n__tidepool_inspect_0 = (\n" ++ indent expression ++ "  )\n"
        WorldObservationTypeSearch _ expression _ ->
          typeProbeHeader ++ expression
            ++ "\n__tidepool_type_search_query = " ++ inert ++ "\n"
        _ -> ""
      candidates = case query of
        WorldObservationInfo question -> keyed question
        WorldObservationType question -> keyed question
        WorldObservationRowFit question definingModule ->
          [alias | (alias,binding) <- Map.toList (worldInputsBindings facts)
            , let symbol = worldBindingSymbol binding
            , Text.unpack (symbolModule symbol) == definingModule
            , Text.unpack (symbolOccurrence symbol) == structuredName question]
        WorldObservationExpression _ _ -> []
        WorldObservationTypeSearch _ _ _ -> Map.keys (worldInputsBindings facts)
      keyed question = case structuredNamespace question of
        StructuredAnyName -> known (structuredName question)
        StructuredValueName -> known (structuredName question)
        _ -> []
      known name = [name | Map.member name (worldInputsBindings facts)]
      expression name = if isSymOcc (mkVarOcc name) then "(" ++ name ++ ")" else name
      probeNames = take (length candidates)
        [name | ordinal <- [0 :: Int ..], let name = "__tidepool_query_name_" ++ show ordinal
          , Map.notMember name (worldInputsBindings facts)]
      demandProbes = unlines [name ++ " () = " ++ expression alias
        | (name,alias) <- zip probeNames candidates]
      source = protected ++ probes ++ "\n" ++ demandProbes
      operand = case query of
        WorldObservationExpression {} -> ObservationExpressionOperand
        WorldObservationTypeSearch _ expression _ -> ObservationTypeOperand
          (length protected + length typeProbeHeader + length expression + 1)
        _ -> ObservationNoOperand
  writeFile path source
  recipe <- generatedCheckingTemplateRecipe flags (CheckedTemplateImports [] [])
    protected source path owner >>= either fail pure
  scope <- heldWorldDemandScope universe timing world
  pure (WorldObservationStage scaffold query (GeneratedScaffoldCompile recipe WorldObservationCompile)
    path directory (length protected) operand probeNames scope)

heldWorldDemandScope :: CompilerUniverse -> Bool -> HeldCompilerWorld -> IO (SegmentDemandScope WorldDemandBinding)
heldWorldDemandScope universe timing (HeldCompilerWorld facts _ _ preparedRef) = do
  WorldPreparedModules table receipts dependencies cached support <- readIORef preparedRef
  case cached of
    Just scope -> pure scope
    Nothing -> do
      emitCount timing "world.cell.demand_scope_builds" 1
      emitCount timing "world.cell.demand_scope_aliases" (toInteger (Map.size (worldInputsBindings facts)))
      scope <- newSegmentDemandScope (universeBootEnvironment universe) (Map.map WorldBaseBinding (worldInputsBindings facts))
      writeIORef preparedRef (WorldPreparedModules table receipts dependencies (Just scope) support)
      pure scope

runWorldObservation :: IO () -> Maybe CompilerProducerIdentity -> CompilerUniverse -> HscEnv -> Bool
  -> IORef InterpreterAttemptState -> HeldCompilerWorld -> CompilerExecutionGrant -> CompilerExecutor
  -> WorldObservationQuery -> Ghc BS.ByteString
runWorldObservation guard producer universe baseEnv timing attempt world grant executor query = do
  stage <- liftIO (prepareWorldObservationStage universe baseEnv timing world query)
  runHeldWorldSource (pure ()) producer universe baseEnv timing attempt world grant executor (WorldObservationSource guard stage)

compileHeldWorldCell :: IO () -> Maybe CompilerProducerIdentity -> CompilerUniverse -> HscEnv -> Bool -> IORef InterpreterAttemptState
  -> HeldCompilerWorld -> CompilerExecutionGrant -> CompilerExecutor -> WorldCellPrepareRequest
  -> WorldCellAdmissionInputs -> WorldCellPrefix -> HeldWorldCellStage -> PipelineSelection result -> Set.Set SymbolIdentity
  -> Ghc (CompletedCompilerResult result)
compileHeldWorldCell guard producer universe baseEnv timing attempt world grant executor question admissionInputs prefix stage selection retained =
  runHeldWorldSource guard producer universe baseEnv timing attempt world grant executor
    (WorldCellSource question admissionInputs prefix stage selection retained)

-- Both closed operations share source policy, dependency preparation, demand
-- resolution and the target HPT hook. Their completion owners remain distinct.
-- The held World source owner translates its typed input failure once for
-- the complete operation, including post-downsweep basis completion.
withHeldWorldInputFailures :: WorldSourceOperation operation -> Ghc value -> Ghc value
withHeldWorldInputFailures operation action = reifyGhc $ \session ->
  reflectGhc action session `catch` translateHeldWorldInputFailure path
  where
    path = case operation of
      WorldCellSource _ _ _ stage _ _ -> heldWorldCellStagePath stage
      WorldObservationSource _ (WorldObservationStage _ _ _ target _ _ _ _ _) -> target

newHeldWorldReader :: CompilerUniverse -> HeldCompilerWorld -> IO WorldInputReader
newHeldWorldReader universe (HeldCompilerWorld _ _ backing _) =
  newWorldAdmissionReader (servicePackageSource (universePackageAssociation universe))
    (universeOriginalInputs universe) (worldBackingPrimary backing)

-- Only immutable compiler facts cross concurrent World operations. GHC's
-- child TmpFs shares the process directory and unique-name issuer but has
-- its own cleanup queues, including for nested Make jobs. The closed World
-- header and quotation policy never admits compile-time execution.
withWorldTask :: CompilerUniverse -> (HscEnv -> Ghc a) -> Ghc a
withWorldTask universe action = reifyGhc $ \session ->
  withCompletionRelease CompilerScopeRestore (forkTmpFsFrom (hsc_tmpfs boot))
    (cleanTempFiles (hsc_logger boot)) (\scratch -> captureCompletion $ do
      borrowed <- forkExactContextWithPackageFacts (universePackageFinder universe) boot
      reflectGhc (action borrowed {hsc_tmpfs=scratch,hsc_interp=Nothing}) session)
    >>= finishCompletion
  where boot = universeBootEnvironment universe

-- The generated driver may require a fresh source alongside the selected
-- originals. Qualification only visits the latter. Lend the corresponding
-- closed subset of a committed graph, never a dangling edge into the part
-- left behind. Qualification checks its exact receiver roots and paths too.
qualificationHeaders :: HscEnv -> WorldImports () -> WorldSourceHeaders -> WorldSourceHeaders
qualificationHeaders env imports headers
  | Just (WorldSupportAttempt boot _ (Just (SelectedWorldSupport policy owners rows _ _)) output)
      <- worldSupportAttempt headers
  , let keys = Map.keysSet (Map.filter physical (worldImportCandidates imports))
        names = Set.map (mkModuleName . snd) keys
  , not (Set.null names), names `Set.isProperSubsetOf` owners
  , let members = [(mkNodeKey (ModuleNode edges summary),row)
          | row@(WorldSupportNode edges stored) <- rows
          , let summary = WG.bindWorldSummary env stored
          , ms_mod_name summary `Set.member` names]
        selected = Set.fromList (map fst members)
  , length members == Set.size names
  , all (\(_,WorldSupportNode edges _) -> all (`Set.member` selected) edges) members =
      let subset = SelectedWorldSupport policy names (map snd members) Nothing Nothing
      in headers {worldSupportAttempt=Just (WorldSupportAttempt boot (Set.toList names) (Just subset) output)}
  | otherwise = headers
  where
    physical PhysicalWorldImportCandidate{} = True
    physical _ = False

runHeldWorldSource :: IO () -> Maybe CompilerProducerIdentity -> CompilerUniverse -> HscEnv -> Bool -> IORef InterpreterAttemptState
  -> HeldCompilerWorld -> CompilerExecutionGrant -> CompilerExecutor -> WorldSourceOperation result -> Ghc result
runHeldWorldSource guard producer universe baseEnv timing attempt
    world@(HeldCompilerWorld facts _ (WorldMaterialization
      {worldMaterializationSources=namespace,worldSourceHints=sourceHints,worldBackingHeaders=headers}) preparedRef) grant executor operation =
    withHeldWorldInputFailures operation $ withWorldTask universe $ \borrowed -> do
  setupObservation <- beginResourceTiming timing
  let (purpose,path,operationDirectory,offset,retained) = case operation of
        WorldCellSource question _ _ stage _ selected ->
          (worldCellStagePurpose stage,heldWorldCellStagePath stage,worldCellPrepareDirectory question,
            heldWorldCellStageOffset stage,selected)
        WorldObservationSource _ (WorldObservationStage _ _ selected target directory _ _ _ _) ->
          (selected,target,directory,0,Set.empty)
      inventories = case operation of
        WorldCellSource _ _ (WorldCellPrefix _ _ _ _ values _ _ _) _ _ _ -> values
        WorldObservationSource {} -> []
  dependencyBasis <- liftIO $ case operation of
    WorldCellSource question _ _ _ selection _ -> traverse (\exchange -> do
      requireNativeDemandOwner exchange (worldCellPrepareAdmission question)
        (worldInputsIdentityBytes facts) (worldInputsCompilerIdentityBytes facts)
      newCompilerDependencyBasis exchange (fromIntegral offset)) (dependencyExchangeFor selection)
    _ -> pure Nothing
  logger <- liftIO (readLogger "tidepool.compiler.world")
  let worldStage = "world.cell.stage"
      traceStageIO stage details = logTrace logger worldStage
        (("stage", LogText stage) : ("target", LogText path) : details)
      traceStage stage details = liftIO (traceStageIO stage details)
  traceStage "acquired" [("directory", LogText operationDirectory)]
  -- Dependency completions use one closed compiler route. Caller-composed
  -- purpose wrappers cannot silently widen the retained dependency policy.
  unless (case operation of
    WorldCellSource {} -> closedWorldCellPurpose purpose
    WorldObservationSource {} -> originalPurpose purpose == WorldObservationCompile) $ liftIO $ do
      emitWorldAcquisitionRejection "world stage purpose" path "operation purpose is outside the admitted closed source route"
      traceStageIO "purpose-refused" []
      throwIO WorldCellUnsupported
  directory <- liftIO (canonicalizePath operationDirectory)
  target <- liftIO (canonicalizePath path)
  unless ((directory ++ [pathSeparator]) `isPrefixOf` target) (liftIO $ do
    traceStageIO "directory-containment-refused"
      [("resolved_target", LogText target),("directory", LogText directory)]
    throwIO WorldCellCorrupt)
  let flags = heldWorldCellFlags baseEnv directory
      nativeDeclarationOwner = case (operation,worldPlannedDeclaration purpose) of
        (WorldCellSource {},Just planned) -> Just
          (mkModule (homeUnitAsUnit (hsc_home_unit borrowed)) (mkModuleName (plannedModule planned)))
        _ -> Nothing
      -- The checked stage issues the boundary; a matching module name in an
      -- ordinary source request cannot acquire it. Resolved value inputs extend
      -- this same policy before the target compiles.
      policy = maybe id withNativeDeclarationBoundary nativeDeclarationOwner
        (retainedContext retained)
  -- Source compatibility runs before the target hook refines value demand.
  -- It must see the same module-scoped plugin as every source issuer.
  setSession (installRetainedUnfoldingsPlugin policy
    ((hscUpdateHPT (const emptyHomePackageTable) (hscUpdateFlags (const flags) borrowed))
      {hsc_hooks=hsc_hooks baseEnv,hsc_logger=hsc_logger baseEnv,hsc_targets=[]}))
  variant <- liftIO (normalVariant purpose)
  recipe <- maybe (liftIO (throwIO WorldCellCorrupt)) pure (pvGeneratedScaffold variant)
  capturedSource <- liftIO (captureGeneratedScaffoldSource recipe path >>= either (\reason -> do
    emitWorldAcquisitionRejection "world stage source recipe" path reason
    traceStageIO "source-recipe-refused" [("detail", LogText reason)]
    throwIO WorldCellCorrupt) pure)
  let sourceText = Text.unpack (capturedGeneratedScaffoldText capturedSource)
  effective <- liftIO (sourceModuleFlags flags sourceText >>= either (throwIO . SourceRejection . renderCellSplitError) pure)
  liftIO (requireWorldHeaderPolicy WorldAuthoredHeader path flags effective)
  demandAttempt <- liftIO $ case parseCapturedGeneratedImports effective capturedSource of
    Left reason -> pure (Left (ModuleDemandParseRejected path reason))
    Right imports -> case (typedPurposePlan purpose, operation) of
      (Just plan, WorldCellSource question _ _ stage _ _)
        | ResidentWorldCell _ _ row <- worldCellPrepareRecipe question ->
            fmap segmentModuleDemand <$> prepareResidentSegmentDemand plan row (heldWorldCellStagePlan stage) imports
      (Just plan, _) -> pure (segmentModuleDemand <$> prepareSegmentDemand plan imports)
      (Nothing, _) | isJust (worldPlannedDeclaration purpose) || originalPurpose purpose == WorldObservationCompile ->
        pure (prepareModuleDemand imports)
      _ -> pure (Left UnprovedRootAbstraction)
  parsedDemand <- either (\reason -> liftIO $ case operation of
    WorldCellSource {} -> do
      emitWorldAcquisitionRejection "world cell parsed demand" path (moduleDemandFailureDetail reason)
      traceStageIO "parsed-demand-refused"
        [("detail", LogText (moduleDemandFailureDetail reason))]
      throwIO WorldCellUnsupported
    WorldObservationSource {} -> do
      emitWorldObservationSourceRejection effective capturedSource reason
      throwIO (SourceRejection (boundedDiagnosticText 4096 (moduleDemandFailureDetail reason)))) pure demandAttempt
  case operation of
    WorldCellSource {} -> pure ()
    WorldObservationSource _ (WorldObservationStage _ _ _ _ _ prefix operand names _) -> do
      either (\detail -> liftIO (throwIO (SourceRejection detail))) pure
        (validateObservationContribution prefix operand names parsedDemand)
  WorldCellAdmissionInputs reader operand <- liftIO $ case operation of
    WorldObservationSource {} -> do
      inputs <- newHeldWorldReader universe world
      pure (WorldCellAdmissionInputs inputs Nothing)
    WorldCellSource _ inputs _ _ _ _ -> pure inputs
  initialBase <- getSession
  initial <- liftIO $ case operation of
    WorldCellSource _ _ prefix _ _ _ -> restoreWorldCellPrefixHomes initialBase prefix
    WorldObservationSource {} -> pure initialBase
  priorInputs <- case operation of
    WorldCellSource _ _ (WorldCellPrefix _ homes _ _ _ _ _ _) _ _ _ -> pure (prefixHydratedInputs homes)
    _ -> pure emptyHydratedInterfaceClosure
  (operandOwner,operandProjection) <- liftIO (hydrateWorldCellOperand priorInputs initial operand)
  operandImports <- either fail pure (checkedValueImportAuthorityFromCaptures
    [capture | WorldCellOperandProjection _ _ capture _ <- maybe [] pure operandProjection])
  let withOperand = hydratedExactEnvironment operandOwner
  operandInputs <- either (liftIO . throwIO) pure
    (mergeHydratedInterfaceClosures [priorInputs,hydratedExactInputs operandOwner])
  setSession withOperand
  headerPolicy <- liftIO (worldDependencyPolicy universe facts)
  disabled <- liftIO sourceReuseDisabledForRequest
  let requests = moduleImportRequests parsedDemand
      hasSource name = case WS.lookupModule namespace (moduleNameString name) False of
        WS.Present _ -> True
        _ -> False
      physicalImports = [name | (name,_,_) <- requests, hasSource name]
  supportAttempt <- case operation of
    WorldCellSource _ _ (WorldCellPrefix 0 EmptyPrefixHomes graph Nothing _ _ _ _) _ _ _
      | not disabled, isNothing operand, null (mgModSummaries' graph), all (\(_,_,boot) -> boot == NotBoot) requests -> liftIO $ do
          WorldPreparedModules _ _ _ _ previous <- readIORef preparedRef
          Just . WorldSupportAttempt (universeBoot universe) physicalImports previous <$> newIORef Nothing
    _ -> pure Nothing
  -- Lend the immutable allocations before the first declaration can tie a
  -- different knot. Hydration selects only overlaps from the receiving TYPE
  -- closure. The offer itself installs no HOME and grants no lexical access.
  initialInputs <- liftIO $ case supportAttempt of
    Just (WorldSupportAttempt _ _ (Just (SelectedWorldSupport issued owners _ (Just homes) _)) _)
      | issued == headerPolicy -> do
          emitCount timing "world.cell.committed_qualification_homes" (toInteger (Set.size owners))
          pure (HeldDeclarationSupport homes)
    Just (WorldSupportAttempt (CompilerBootContext boot finderFacts) _ _ _) ->
      pure (NewDeclarationSupport finderFacts boot)
    _ -> pure (PrivateDeclarationInputs operandInputs)
  declarationInputs <- liftIO (hydrateWorldDeclarationInputs reader initialInputs withOperand facts)
  (current,privateInputs,verifiedDeclarations) <- either (\reason -> liftIO $ do
    emitWorldAcquisitionRejection "world declaration type input" path reason
    traceStageIO "declaration-inputs-refused" [("detail", LogText reason)]
    throwIO WorldCellCorrupt) pure declarationInputs
  previousImports <- liftIO $ forM verifiedDeclarations $ \declaration -> do
    let artifact = verifiedWorldDeclarationInterface declaration
        entries = [entry | entry <- verifiedWorldDeclarationTypeInputs declaration
          , worldTypeEntryArtifact entry == artifact]
    iface <- case entries of
      [entry] -> pure (worldTypeEntryInterface entry)
      _ -> throwIO WorldCellCorrupt
    pure (mi_module iface,mi_iface_hash (mi_final_exts iface),verifiedWorldDeclarationExports declaration)
  let declarationImports = previousImports ++ map plannedDeclarationImportInventory inventories
      refineDeclarationImports environment parsed = do
        local <- case originalPurpose purpose of
          OriginalDeclarationCompile -> refineOriginalDeclaration purpose environment parsed
          _ -> pure parsed
        refineProgramDeclarationImports declarationImports environment local
  accumulated <- liftIO (newIORef privateInputs)
  traceStage "declaration-inputs-propagated" []
  capturedRequests <- either (liftIO . fail) pure
    (capturedImportIntents (moduleDemandCapturedImports parsedDemand))
  let sourceInputs = WorldSourceHeaders namespace (if disabled then Nothing else Just headers) Nothing headerPolicy
        (servicePackageSource (universePackageAssociation universe))
  pendingImports <- withHeldWorldSourceRefusal $ liftIO
    (readWorldImportBasis sourceInputs reader current facts verifiedDeclarations
      capturedRequests parsedDemand)
  traceStage "import-basis-issued" []
  prefixImports <- liftIO $ case operation of
    WorldCellSource _ _ prefix _ _ _ -> worldCellPrefixLexicalOwners current prefix
    WorldObservationSource {} -> pure (WorldPrefixLexicalOwners Map.empty)
  setSession current
  -- Demanded values have source-less owners. Dependencies retain their own
  -- module-local policy; the target hook installs the resolved value policy.
  let privateDependencies = case operation of
        WorldCellSource _ _ (WorldCellPrefix _ _ _ previous _ _ _ _) _ _ _ -> previous
        WorldObservationSource {} -> Nothing
  dependencies <- liftIO (beginHeldWorldDependencyAttempt timing universe world privateDependencies)
  let headerTable = sourceInputs {worldSupportAttempt=supportAttempt}
      initialImports = InitialWorldImports (siblingQualification (universeWorlds universe) facts dependencies)
      offeredImports = WorldImports (stageImportTypeInputs pendingImports)
        (Map.map pendingWorldImportCandidate (stageImportCandidates pendingImports)) [] ()
  importBasis <- qualifyWorldImportSources accumulated (qualificationHeaders current offeredImports headerTable)
    initialImports offeredImports
  qualifiedGraph <- if isJust supportAttempt
    then liftIO (qualifiedDriverGraph (Just headerTable) importBasis physicalImports)
    else pure Nothing
  traceStage "import-sources-qualified" []
  qualified <- getSession
  importPrivate <- liftIO (readIORef accumulated)
  importHydrated <- liftIO (hydrateWorldImportBasis importPrivate importBasis qualified)
  liftIO (accumulateHydratedInterfaces accumulated (hydratedExactInputs importHydrated))
  setSession (hydratedExactEnvironment importHydrated)
  traceStage "import-basis-hydrated" []
  resolvedRef <- liftIO (newIORef Nothing)
  acquiredRef <- liftIO (newIORef Nothing)
  nativeRef <- liftIO (newIORef Nothing)
  let requireNative = readIORef nativeRef >>= maybe (do
        traceStageIO "native-inputs-missing" []
        throwIO WorldCellCorrupt) pure
      requireResolved = readIORef resolvedRef >>= maybe (do
        traceStageIO "resolved-inputs-missing" []
        throwIO WorldCellCorrupt) pure
  importsRef <- liftIO (newIORef Nothing)
  identity <- liftIO newTimingRequestIdentity
  start <- monotonicTime
  resources <- beginResourceTiming timing
  seed <- liftIO (ordinarySourceVersions <$> readIORef (universeOrdinaryVersions universe))
  let cycle = worldDependencyCycle timing dependencies seed universe attempt
      discoverable name = Set.member (moduleNameString name) sourceHints && hasSource name
      withAliases = variant
        { pvCompilerProducer=producer
        , pvDownsweepExcludes=maybe [] (pure . mkModuleName . exactModule . worldCellOperandInterface) operand
            ++ [name | entry <- worldImportEntries importBasis
              ,let name=mkModuleName (exactModule (worldTypeEntryArtifact entry))
              ,not (discoverable name)]
            ++ case operation of
              WorldCellSource _ _ prefix _ _ _ -> map ms_mod_name (worldCellPrefixOriginalSummaries prefix)
              WorldObservationSource {} -> []
        , pvWorldOriginalBindings=Map.empty
        , pvWorldCompletedDependencies=privateDependencies
        , pvDependencyBasis=dependencyBasis
        , pvWorldOperand=operand
        , pvSourceRoute=CellRoute WorldSourceInputBasis
            {wsibOwner=reader,wsibFacts=facts,wsibReceipt=importsRef
            ,wsibSourceHeaders=headerTable,wsibQualifiedGraph=qualifiedGraph
            ,wsibDemand=parsedDemand,wsibAccumulated=accumulated,wsibImports=importBasis
            ,wsibPrefix=prefixImports,wsibDeclarations=verifiedDeclarations,wsibIntents=capturedRequests
            ,wsibHydratedImports=importHydrated}
        , pvHostBindingTypeInputs = \sourceBasis -> do
            completed <- requireWorldSourceInputBasis sourceBasis
            resolved <- requireResolved
            pure (worldResolvedTypes resolved ++ worldImportEntries (wsibImports completed)
              ++ concatMap verifiedWorldDeclarationTypeInputs (wsibDeclarations completed)
              ++ maybe [] (Map.elems . worldCellOperandTypes) operand)
        , pvTransformParsed = \sourceBasis admitted target environment summary parsed -> do
            completed <- requireWorldSourceInputBasis sourceBasis
            let quoteInputs = worldModuleQuoteInputs operation (wsibDemand completed) (wsibImports completed) (wsibAccumulated completed)
            annotated <- if ms_mod_name summary /= target
              then pvTransformParsed variant (pvWorldSources variant) admitted target environment summary parsed
              else do
                transformed <- case originalPurpose purpose of
                  -- The shared import-only recipe below owns this case for
                  -- both demand and final checking.
                  OriginalDeclarationCompile -> pure parsed
                  _ -> installResidentBody parsedDemand parsed
                    >>= pvTransformParsed variant (pvWorldSources variant) admitted target environment summary
                annotations <- requireNative
                annotateNativeModule annotations transformed
            if ms_mod_name summary /= target then pure annotated else do
              resolved <- requireResolved
              declared <- refineDeclarationImports environment annotated
              aliased <- transformCompletedValueAliases (worldResolvedAliases resolved) environment declared
              (quoteAdmissions,quoteCaptures) <- quoteInputs admitted
              lowerModuleBashQuotes (CapturedSources namespace) quoteAdmissions quoteCaptures environment parsedDemand aliased
        , pvPlan = \sourceBasis directory enabled target observation@(SourceGraphObservation graph _ _) loadGraph exact matched -> do
            completed <- liftIO (requireWorldSourceInputBasis sourceBasis)
            let importBasis = wsibImports completed
                importHydrated = wsibHydratedImports completed
            forM_ nativeDeclarationOwner $ \owner ->
              unless (target == moduleName owner
                && [ms_mod summary | ModuleNode _ summary <- mgModSummaries' graph
                     , ms_mod_name summary == target, ms_hsc_src summary == HsSrcFile] == [owner])
                (liftIO (throwIO WorldCellCorrupt))
            environment <- getSession
            prefixEnvironment <- case operation of
              WorldCellSource _ _ prefix _ _ _ -> do
                summary <- case [summary | ModuleNode _ summary <- mgModSummaries' graph
                    , ms_mod_name summary == target, ms_hsc_src summary == HsSrcFile] of
                  [summary] -> pure summary
                  _ -> liftIO (throwIO WorldCellCorrupt)
                liftIO (restoreWorldCellPrefixFor directory observation importBasis summary environment {hsc_mod_graph=graph} prefix)
              WorldObservationSource {} -> pure environment {hsc_mod_graph=graph}
            ready <- liftIO $ do
              imported <- restoreWorldImportBasis directory observation importHydrated operandImports importBasis prefixEnvironment
              restoreWorldCellOperandFor directory observation operandProjection imported
            setSession ready
            planned <- pvPlan variant (pvWorldSources variant) directory enabled target observation loadGraph exact matched
            let sourceOwners = Set.fromList
                  [(unitString (moduleUnit (ms_mod summary)),moduleNameString (ms_mod_name summary))
                  | ModuleNode _ summary <- mgModSummaries' graph]
            pure planned
              { pepRegime = WorldPhaseEnvironment WorldPhasePlan
                  { wmpViews=directory,wmpObservation=observation,wmpOperation=operation
                  , wmpImportHydrated=importHydrated,wmpOperandImports=operandImports
                  , wmpImportBasis=importBasis,wmpOperand=operandProjection
                  , wmpTarget=target,wmpSourceOwners=sourceOwners,wmpMatched=matched
                  , wmpNamespace=namespace
                  , wmpInputOwner=reader,wmpFacts=facts
                  , wmpAccumulated=accumulated,wmpPath=path,wmpOffset=offset
                  , wmpPurpose=purpose,wmpDeclarationImports=declarationImports
                  , wmpParsedDemand=parsedDemand,wmpAcquired=acquiredRef,wmpResolved=resolvedRef,wmpNative=nativeRef
                  , wmpTiming=enabled,wmpPolicy=policy
                  }
              }
        }
  let runStage :: PipelineSelection checked -> Ghc checked
      runStage selection = runCompileCycle (WithCompilerExecution grant executor selection) cycle policy
        Nothing timing identity start resources withAliases path
      completeDependencies = do
        final <- getSession
        pending <- liftIO $ timeDetailPhase timing "world_completion" "dependency_staging"
          (stageHeldWorldDependencies executor dependencies withAliases final path)
        recovery <- liftIO (worldDependencyRecovery dependencies)
        (selected,sourceImports) <- liftIO (readIORef importsRef >>= maybe (do
          traceStageIO "dependency-imports-missing" []
          throwIO WorldCellCorrupt) pure)
        pure (pending,recovery,selected,sourceImports)
  endResourceTiming setupObservation "world_stage_setup" "before_compile_cycle"
  case operation of
    WorldCellSource question _ _ stage selection _ -> do
      traceStage "compiler-stage-started" []
      result <- runStage selection
      traceStage "compiler-stage-completed" []
      reifyGhc $ \session -> withCompilerTiming WorldCompletion $ \completionTiming ->
        reflectGhc (do
          let measureCompletion :: CompilerTimingPhase -> Ghc a -> Ghc a
              measureCompletion phase action = reifyGhc $ \active ->
                measureCompilerTimingPhase completionTiming phase (reflectGhc action active)
          final <- getSession
          resolved <- liftIO requireResolved
          (pending,recovery,WorldSourceSelection sourceBasis imports completedImports _ _,sourceImports) <- measureCompletion CompletionEvidence completeDependencies
          traceStage "dependencies-completed" []
          selectedInterfaces <- liftIO (readIORef accumulated)
          selectedPhase <- liftIO $ measureCompilerTimingPhase completionTiming CompletionAdmission
            (bindHydratedInterfacePhase (worldResolvedSelectedPhase resolved) final)
          let selectedTypeArtifacts = nub [worldTypeEntryArtifact entry
                | entry <- worldResolvedTypes resolved ++ worldImportEntries completedImports
                    ++ concatMap verifiedWorldDeclarationTypeInputs verifiedDeclarations
                    ++ maybe [] (Map.elems . worldCellOperandTypes) operand]
          selectedTypes <- either (liftIO . throwIO) pure
            (selectHydratedInterfaceInputs selectedTypeArtifacts selectedInterfaces)
          traceStage "selected-type-bodies-validated" []
          original <- liftIO $ measureCompilerTimingPhase completionTiming CompletionAdmission $ traverse (\planned -> do
            inventory <- certifyPlannedDeclaration planned final >>= either fail pure
            pure (planned,inventory)) (worldPlannedDeclaration purpose)
          frozenDependencies <- liftIO $ measureCompilerTimingPhase completionTiming CompletionEvidence
            (timeDetailPhase timing "world_completion" "dependency_basis_freeze"
              (traverse freezeDependencyBasis dependencyBasis))
          let slots = worldCellPrepareSlots question
              -- The admitted prologue contributes no executable roots. A
              -- declaration or another executable stage requires full support.
              singleExecutable = isJust (heldWorldCellStageTypedSource stage)
                && offset + length (heldWorldCellStageItems stage) == length slots
                && case take offset slots of
                  [] -> True
                  [(0,PlannedPrologue _)] -> True
                  _ -> False
          pure (CompletedWorldCompilerResult result recovery guard
            (WorldCompilerCompletion
              WorldCellInputs
                { worldCellSingleExecutableStage=singleExecutable
                , worldCellResidentSource=capturedResidentBody capturedSource
                , worldCellRetainedGenerations=worldResolvedGenerations resolved
                , worldCellCompilerInputReferences=worldResolvedReferences resolved
                , worldCellImportCompletion=sourceImports,worldCellExactImports=imports
                , worldCellSourceBasis=sourceBasis
                , worldCellHydratedInterfaces=selectedInterfaces,worldCellSelectedInterfaces=selectedPhase
                , worldCellSelectedTypeInterfaces=selectedTypes,worldCellDependencyBasis=frozenDependencies }
              pending original) Nothing)) session
    WorldObservationSource requireActive (WorldObservationStage _ query _ _ _ _ _ _ _) -> do
      checked <- runStage CheckedEnvironment
      unless (Map.member "__tidepool_inspection_row" (crInspectionProbes checked))
        (liftIO (throwIO WorldQueryCorrupt))
      resolved <- liftIO requireResolved
      answers <- reifyGhc $ \session -> withInspectionWork $ \work ->
        reflectGhc (runWorldInspectionGhc work (crHscEnv checked) (crTargetTcGblEnv checked)
          (crTargetRdrEnv checked) (crInspectionProbes checked)
          (completedValueAliasIds (worldResolvedAliases resolved)) [observationInspection query]) session
      let encoded = encodeInspectionResults answers
      _ <- liftIO (evaluate (BS.length encoded))
      (pending,_,_,_) <- completeDependencies
      liftIO $ do
        requireActive
        requireCompilerExecutorOpen executor
        commitHeldWorldDependencies pending world
      pure encoded

observationInspection :: WorldObservationQuery -> InspectionRequest
observationInspection query = case query of
  WorldObservationInfo question -> InspectStructuredInfoOf question
  WorldObservationType question -> InspectStructuredTypeOf question
  WorldObservationRowFit question owner -> InspectKeyedAvailability question owner
  WorldObservationExpression _ expression -> InspectTypeOf expression
  WorldObservationTypeSearch _ expression limit -> InspectTypeSearchBounded expression limit

-- The admission owner is the sole rendered-stage producer. Descriptive
-- getters cannot replace the source, plan or purpose consumed at compilation.
renderHeldWorldCellStage :: DynFlags -> WorldCellPrepareRequest -> CellSourcePlan
  -> [HeldWorldCellItem] -> Int -> IO HeldWorldCellStage
renderHeldWorldCellStage flags question plan items offset = do
  let recipe = worldCellPrepareRecipe question
      directory = worldCellPrepareDirectory question </> "stage-" ++ show offset
      reservation = hexBytes (worldCellPrepareAdmission question)
      slots :: [(Word64,PlannedCellSlot)]
      slots = [(fromIntegral (heldWorldCellItemOrdinal item),heldWorldCellItemSlot item) | item <- items]
  createDirectoryIfMissing True directory
  rendered <- case (cellPlanItems plan,slots) of
    ([item],[(_,slot)]) | sbKind (cellAnalysisVerdict item) == KDecl -> do
      generation <- case slot of
        PlannedPrologue value -> pure value
        PlannedDeclaration value -> pure value
        _ -> throwIO WorldCellCorrupt
      wrapper <- either fail pure (originalDeclarationWrapper (cellEnvironmentSource recipe))
      original <- either (fail . show) pure (preparePlannedDeclaration
        (sessionModuleString (SessionModule LibMod (Generation generation))) wrapper plan)
      let path = directory </> plannedModule original ++ ".hs"
      writeFile path (plannedSource original)
      imports <- either fail pure (captureProtectedTemplateImportsAt "{{CELL_IMPORTS}}" flags wrapper)
      mapped <- either fail pure (renderProtectedTemplateImports (plannedSourceLineOffset original) imports)
      scaffold <- generatedCheckingTemplateRecipeWithImportRendering flags (CheckedTemplateImports [] [])
        mapped wrapper (plannedSourceImports original) path (plannedModule original) >>= either fail pure
      let purpose = GeneratedScaffoldCompile scaffold (GeneratedInstanceCheck (cellGeneratedInstanceRecipe plan)
              (WorldPlannedDeclarationCompile original))
      pure (WorldRenderedOriginal original purpose path)
    _ -> do
      checking <- either fail pure (replaceTemplateModuleHeader "module CellCheck where" (cellEnvironmentSource recipe))
      let valueSlots = [(fromIntegral ordinal,placement) | (ordinal,slot) <- slots
            , placement <- case slot of
                PlannedBind value -> [ValuePlacement value]
                PlannedExpression -> [ExpressionPlacement]
                _ -> []]
      unless (length valueSlots == length slots) (throwIO WorldCellCorrupt)
      let identity = ["held-world-cell-v1",worldCellPrepareIdentity question
            ,hexBytes (SHA256.hash (worldCellPreparePlan question))]
          template = case recipe of
            ResidentWorldCell{} -> ResidentHeader checking
            WorldCellRecipe{} -> BodyTemplate checking
      (owner,source) <- either fail pure (prepareWorldTypedSegmentSource identity template plan reservation valueSlots)
      let path = directory </> owner ++ ".hs"
      scaffold <- issueTypedSegmentScaffold flags source path owner
      let purpose = GeneratedScaffoldCompile scaffold (GeneratedInstanceCheck (cellGeneratedInstanceRecipe plan)
              (TypedSegmentCompile (preparedTypedSegmentPlan source) (preparedTypedSegmentOperations source)
                (WorldSegmentCompile)))
      pure (WorldRenderedTyped source purpose path)
  pure (HeldWorldCellStage plan items offset rendered)

worldPlannedDeclaration :: CompilePurpose -> Maybe PlannedDeclaration
worldPlannedDeclaration (WorldPlannedDeclarationCompile planned) = Just planned
worldPlannedDeclaration (GeneratedScaffoldCompile _ inner) = worldPlannedDeclaration inner
worldPlannedDeclaration (GeneratedInstanceCheck _ inner) = worldPlannedDeclaration inner
worldPlannedDeclaration _ = Nothing

worldPurposeMatchesStage :: WorldCellPrepareRequest -> Int -> CellSourcePlan -> CompilePurpose -> Bool
worldPurposeMatchesStage question offset plan purpose = case (typedPurposePlan purpose,worldPlannedDeclaration purpose) of
  (Just typed,Nothing) ->
    map (fromIntegral . plannedItemOrdinal) (typedSegmentPlanItems typed) == map fst slots
      && map plannedItemGeneration (typedSegmentPlanItems typed) == map (slotGeneration . snd) slots
      && all ((/= KDecl) . sbKind . cellAnalysisVerdict) (cellPlanItems plan)
  (Nothing,Just original) -> case (slots,cellPlanItems plan) of
    ([(_,slot)],[item]) -> sbKind (cellAnalysisVerdict item) == KDecl
      && maybe False (\generation -> plannedModule original == sessionModuleString (SessionModule LibMod (Generation generation))) (slotGeneration slot)
      && map cellAnalysisSourceItems (cellPlanItems (plannedCheckPlan original)) == map cellAnalysisSourceItems (cellPlanItems plan)
    _ -> False
  _ -> False
  where
    slots = take (length (cellPlanItems plan)) (drop offset (worldCellPrepareSlots question))
    slotGeneration (PlannedPrologue value) = Just value
    slotGeneration (PlannedDeclaration value) = Just value
    slotGeneration (PlannedBind value) = Just value
    slotGeneration PlannedExpression = Nothing

worldCellPrefixOriginalSummaries :: WorldCellPrefix -> [ModSummary]
worldCellPrefixOriginalSummaries (WorldCellPrefix _ _ graph _ _ _ _ _) =
  [summary | ModuleNode _ summary <- mgModSummaries' graph]

worldCellPrefixLexicalOwners :: HscEnv -> WorldCellPrefix -> IO WorldPrefixLexicalOwners
worldCellPrefixLexicalOwners environment prefix@(WorldCellPrefix _ prefixHomes _ _ _ _ _ _) = do
  let homes = prefixHomeTable prefixHomes
  owners <- forM (worldCellPrefixOriginalSummaries prefix) $ \summary -> do
    let owner = ms_mod summary
    home <- maybe (throwIO WorldCellCorrupt) pure (lookupHpt homes (moduleName owner))
    unless (mi_module (hm_iface home) == owner) (throwIO WorldCellCorrupt)
    pure $ if moduleUnit owner == homeUnitAsUnit (hsc_home_unit environment)
      && ms_hsc_src summary == HsSrcFile
      then Map.singleton (moduleName owner) (unitString (moduleUnit owner))
      else Map.empty
  WorldPrefixLexicalOwners <$> mergeWorldLexicalOwners owners

-- Keep the actual successful compiler homes. Re-typechecking their interfaces
-- would construct another details knot and lose the completed stage's Names.
-- The table follows the captured interface requirements of held Originals.
-- Staged values stay in the demand scope until an Original actually uses them;
-- retaining such an interface never adds it to the lexical source graph.
restoreWorldCellPrefixHomes :: HscEnv -> WorldCellPrefix -> IO HscEnv
restoreWorldCellPrefixHomes environment (WorldCellPrefix _ prefixHomes _ _ _ _ _ _) = do
  let homes = prefixHomeTable prefixHomes
  case prefixHomes of
    EmptyPrefixHomes -> pure environment
    CompletedPrefixHomes selected _ _
      | null (eltsHpt (hsc_HPT environment))
      , homeUnitAsUnit (hsc_home_unit environment)
          == homeUnitAsUnit (hsc_home_unit (hydratedExactEnvironment selected)) ->
          pure (hscUpdateHPT (const homes) environment)
      | otherwise -> foldM restore environment (eltsHpt homes)
  where
    restore current home = do
      let owner = mi_module (hm_iface home)
      unless (moduleUnit owner == homeUnitAsUnit (hsc_home_unit current)) (throwIO WorldCellCorrupt)
      selected <- case lookupHpt (hsc_HPT current) (moduleName owner) of
        Nothing -> pure home
        Just existing -> do
          unless (sameWorldCellHome existing home) (throwIO WorldCellCorrupt)
          pure home {hm_linkable=hm_linkable existing}
      pure (hscUpdateHPT (\table -> addToHpt table (moduleName owner) selected) current)

sameWorldCellHome :: HomeModInfo -> HomeModInfo -> Bool
sameWorldCellHome left right = mi_module (hm_iface left) == mi_module (hm_iface right)
  && mi_hsc_src (hm_iface left) == mi_hsc_src (hm_iface right)
  && mi_iface_hash (mi_final_exts (hm_iface left)) == mi_iface_hash (mi_final_exts (hm_iface right))

-- Make supplies a phase-specific dependency environment. Restore the justified
-- lexical graph there, before rnImports and instance/family lookup, while
-- retaining every fresh phase node and its current compiler state.
restoreWorldCellPrefixFor :: CycleInterfaceViews -> SourceGraphObservation -> WorldImportBasis -> ModSummary -> HscEnv -> WorldCellPrefix -> IO HscEnv
restoreWorldCellPrefixFor views observation basis summary environment prefix = do
  ready <- restoreWorldCellPrefixHomes environment prefix
  demand <- worldCellPrefixLexicalDemand observation basis summary ready prefix
  case demand of
    Nothing -> pure ready
    Just (selected,lexical) -> do
      owner <- hydrateInterfaceInputs ready selected
      installed <- installLexicalInterfaces views owner lexical
        >>= either (throwIO . InterfaceCapturedSelectionFailure) pure
      pure (installedLexicalEnvironment installed)

worldCellPrefixLexicalDemand :: SourceGraphObservation -> WorldImportBasis -> ModSummary -> HscEnv -> WorldCellPrefix
  -> IO (Maybe (CapturedInterfaceInputs,LexicalInstallInputs))
worldCellPrefixLexicalDemand observation@(SourceGraphObservation observedGraph _ _) basis summary ready
    (WorldCellPrefix _ prefixHomes graph _ _ _ _ _) = do
  let captured = prefixHydratedInputs prefixHomes
      physicalArtifacts = Map.map fst (worldPhysicalImports (worldImportSelection basis))
      physicalOwners = Map.keysSet physicalArtifacts
      observed = Map.fromList [(mkNodeKey node,node) | node <- mgModSummaries' observedGraph]
      originalRetained = mgModSummaries' graph
      byKey = Map.fromList [(mkNodeKey node,node) | node <- originalRetained]
      roots = [mkNodeKey node | node@(ModuleNode _ current) <- originalRetained
        , mkNodeKey node `Set.member` Set.fromList (sourceImportNodeKeys summary)]
      close seen [] = seen
      close seen (key:pending)
        | key `Set.member` seen = close seen pending
        | otherwise = case Map.lookup key byKey of
            Just (ModuleNode edges _) -> close (Set.insert key seen) (edges ++ pending)
            _ -> close (Set.insert key seen) pending
      demanded = close Set.empty roots
  capturedInputs <- either throwIO pure (hydratedClosureAsCapturedInputs captured)
  let demandedModules = Set.fromList [ms_mod current | node@(ModuleNode _ current) <- originalRetained
        , mkNodeKey node `Set.member` demanded, ms_hsc_src current == HsSrcFile]
      byOwner = Map.fromList [(mi_module iface,artifact)
        | product' <- verifiedInterfaceProducts capturedInputs
        , let (artifact,iface) = verifiedExactInterface product']
  demandedArtifacts <- forM (Set.toAscList demandedModules) $ \owner ->
    maybe (throwIO (InterfaceInputMissing
      (unitString (moduleUnit owner),moduleNameString (moduleName owner)))) pure (Map.lookup owner byOwner)
  selected <- either throwIO pure (selectCapturedInterfaceInputs capturedInputs demandedArtifacts)
  forM_ demandedArtifacts $ \artifact ->
    forM_ (Map.lookup (mkModule (stringToUnit (exactUnit artifact)) (mkModuleName (exactModule artifact))) physicalArtifacts) $ \physical ->
      unless (exactSha256 artifact == exactSha256 physical)
        (throwIO (WorldInputsFailure WorldInputsCorrupt "World prefix physical TYPE differs from its admitted proof"))
  retained <- forM [node | node <- mgModSummaries' graph,mkNodeKey node `Set.member` demanded] $ \node -> case node of
    ModuleNode _ retainedSummary | ms_mod retainedSummary `Set.member` physicalOwners -> do
      current <- maybe (throwIO (WorldInputsFailure WorldInputsCorrupt
        "World prefix physical owner lacks its issued source observation")) pure (Map.lookup (mkNodeKey node) observed)
      case current of
        ModuleNode _ selected | ms_mod selected == ms_mod retainedSummary
          && ms_hsc_src selected == ms_hsc_src retainedSummary
          && ms_hs_hash selected == ms_hs_hash retainedSummary -> pure current
        _ -> throwIO (WorldInputsFailure WorldInputsCorrupt "World prefix physical source differs from its completed source")
    _ -> pure node
  let virtualArtifacts = [artifact | artifact <- demandedArtifacts
        , mkModule (stringToUnit (exactUnit artifact)) (mkModuleName (exactModule artifact)) `Set.notMember` physicalOwners]
      present = Set.fromList (map mkNodeKey (mgModSummaries' (hsc_mod_graph ready)))
      retainedKeys = Set.fromList (map mkNodeKey retained)
      imports = Map.fromList
        [(mkNodeKey node,Set.fromList (sourceImportNodeKeys current))
          | node@(ModuleNode _ current) <- mgModSummaries' (hsc_mod_graph ready)]
      addEdges node@(ModuleNode edges current) =
        let imported = Set.toList (Map.findWithDefault Set.empty (mkNodeKey node) imports
              `Set.intersection` retainedKeys)
            inherited = [dependency | retainedNode@(ModuleNode dependencies _) <- retained
              , mkNodeKey retainedNode == mkNodeKey node, dependency <- dependencies]
        in ModuleNode (Set.toList (Set.fromList (edges ++ imported ++ inherited))) current
      addEdges node = node
      current = map addEdges (mgModSummaries' (hsc_mod_graph ready))
      missing = [node | node <- retained, mkNodeKey node `Set.notMember` present]
  pure $ if Set.null demanded then Nothing else Just
    (selected,CompletedPrefixLexicalInputs observation (mkModuleGraph (current ++ missing)) virtualArtifacts)

restoreWorldCellPrefixForPhase :: CycleInterfaceViews -> SourceGraphObservation -> WorldImportBasis -> ModSummary
  -> WorldCellPrefix -> PhaseHomeAuthority -> IO (PhaseHomeAuthority,HydratedExactInterfaces)
restoreWorldCellPrefixForPhase views observation basis summary prefix@(WorldCellPrefix _ prefixHomes _ _ _ _ _ _) authority = do
  support <- case prefixHomes of
    EmptyPrefixHomes -> restoreCompletedInterfaceInputsForPhase authority emptyHydratedInterfaceClosure
    CompletedPrefixHomes selected _ _ -> restoreHydratedInterfacePhase authority selected
  advanced <- advancePhaseHomeAuthority authority support
  demand <- worldCellPrefixLexicalDemand observation basis summary (phaEnvironment advanced) prefix
  case demand of
    Nothing -> pure (advanced,support)
    Just (selected,lexical) -> do
      owner <- hydrateInterfaceInputsForPhase advanced selected
      selectedAuthority <- advancePhaseHomeAuthority advanced owner
      installed <- installLexicalInterfaces views owner lexical
        >>= either (throwIO . InterfaceCapturedSelectionFailure) pure
      settled <- advancePhaseAuthorityEnvironment selectedAuthority (installedLexicalEnvironment installed)
      bound <- bindHydratedInterfacePhase support (phaEnvironment settled)
      pure (settled,bound)

-- Retain the successful graph projection, including SOURCE/boot identity.
-- Virtual locations keep these completed nodes out of Make without retaining
-- paths or buffers owned by an earlier stage's disposable source directory.
retainWorldCellOriginal :: PreparedPipelineResult -> WorldCompilerCompletion
  -> Map.Map (String,String) CanonicalInterfaceProof -> PrefixHomeInterfaces -> ModuleGraph -> PlannedDeclaration
  -> IO (PrefixHomeInterfaces,ModuleGraph)
retainWorldCellOriginal prepared completion certified previousHomes graph planned = do
  let previousInputs = prefixHydratedInputs previousHomes
  previousCaptured <- either throwIO pure (hydratedClosureAsCapturedInputs previousInputs)
  -- The finalized producer supplies immutable bytes. Retention below selects
  -- the successful phase's actual HMI, including GHC's tied SOURCE details.
  original <- maybe (throwIO WorldCellCorrupt) (pure . finalizedHomeModInfo)
    (Map.lookup (mkModuleName (plannedModule planned)) (pprFinalizedModules prepared))
  unless (mi_module (hm_iface original) == mkModule
      (homeUnitAsUnit (hsc_home_unit environment)) (mkModuleName (plannedModule planned)))
    (throwIO WorldCellCorrupt)
  root <- case [node | node@(ModuleNode _ summary) <- completed
      , ms_mod summary == mi_module (hm_iface original), ms_hsc_src summary == HsSrcFile] of
    [node] -> pure (mkNodeKey node)
    _ -> throwIO WorldCellCorrupt
  let selected = visit Set.empty [root]
      added = [virtualize selected node | node <- completed
        , mkNodeKey node `Set.member` selected, mkNodeKey node `Set.notMember` known]
      modules = Set.fromList [ms_mod summary | ModuleNode _ summary <- added]
  retained <- retainHomes Set.empty homes (Set.toList modules)
  let imported = worldCellHydratedInterfaces (worldCompilerCompletionInputs completion)
  let sessionCaptures = prInjectedSessionInterfaces (pprPipelineResult prepared)
        ++ prProducedSessionInterfaces (pprPipelineResult prepared)
      sessionRows = [ (ExactIfaceArtifact (unitString (moduleUnit owner)) (moduleNameString (moduleName owner))
            ("<completed-value>/" ++ moduleNameString (moduleName owner)) (artifactSha256 body)
            (maybe [] (\(_,_,required) -> required) (capturedSessionInterfaceEvidence capture)),capture)
        | capture <- sessionCaptures,let (owner,body) = capturedSessionInterfaceBody capture]
  -- Existing imported rows supply the dependency closure before completed
  -- session/source products replace only their own actual compiler allocation.
  importedInputs <- either throwIO pure
    (mergeHydratedInterfaceClosures [previousInputs,imported])
  let alreadyCaptured = Set.fromList [(exactUnit artifact,exactModule artifact)
        | product' <- verifiedInterfaceProducts previousCaptured,let (artifact,_) = verifiedExactInterface product']
      selectedFinalized = [original | original <- Map.elems (pprFinalizedModules prepared)
        , let owner = mi_module (hm_iface (finalizedHomeModInfo original))
        , (unitString (moduleUnit owner),moduleNameString (moduleName owner)) `Set.notMember` alreadyCaptured
        , isJust (lookupHpt retained (moduleName owner))]
  completedInterfaces <- forM selectedFinalized $ \product' -> do
    let owner = mi_module (hm_iface (finalizedHomeModInfo product'))
    pprCompletedModuleInterface prepared (moduleName owner) >>= maybe (throwIO WorldCellCorrupt) pure
  allInputs <- captureCompletedInterfaceInputs environment importedInputs sessionRows completedInterfaces
  let retainedOwners =
        [(unitString (moduleUnit (mi_module (hm_iface home))),moduleNameString (moduleName (mi_module (hm_iface home))))
          | home <- eltsHpt retained]
  -- Fresh GHC products above issue their own usage requirements. Imported
  -- products already carry their authoritative closure, including source-less
  -- Join reexports which cannot be recovered from mi_usages. Select that
  -- closure once, then retain its existing compiler allocations as one owner.
  allCaptured <- either throwIO pure (hydratedClosureAsCapturedInputs allInputs)
  captured <- either throwIO pure (selectCapturedInterfaceOwners allCaptured retainedOwners)
  selectedClosure <- either throwIO pure (selectHydratedInterfaceInputs
    [artifact | product' <- verifiedInterfaceProducts captured, let (artifact,_) = verifiedExactInterface product'] allInputs)
  installed <- retainPhaseSelectedInterfaceInputs environment
    (worldCellSelectedInterfaces (worldCompilerCompletionInputs completion)) selectedClosure
  sources <- capturePrefixBashQuoteSources certified captured
  -- Keep exactly the selected HMI allocations. The successful compiler's
  -- entire HPT may contain private homes outside this prefix.
  let selectedHomes = map snd (hydratedExactInterfaces installed)
  forM_ selectedHomes $ \home ->
    unless (moduleUnit (mi_module (hm_iface home)) == homeUnitAsUnit (hsc_home_unit environment))
      (throwIO WorldCellCorrupt)
  let table = foldr (\home hpt -> addToHpt hpt (moduleName (mi_module (hm_iface home))) home)
        emptyHomePackageTable selectedHomes
  pure (CompletedPrefixHomes installed sources table,mkModuleGraph (mgModSummaries' graph ++ added))
  where
    environment = prHscEnv (pprPipelineResult prepared)
    homes = prefixHomeTable previousHomes
    completed = mgModSummaries' (hsc_mod_graph environment)
    prior = mgModSummaries' graph
    nodes = Map.fromList [(mkNodeKey node,node) | node <- completed ++ prior]
    known = Set.fromList (map mkNodeKey prior)
    dependencies = Map.fromListWith Set.union
      [(mkNodeKey node,Set.fromList (nodeDependencies False node ++ sourceImportNodeKeys summary))
        | node@(ModuleNode _ summary) <- completed ++ prior]
    lexical (ModuleNode _ summary) = case
        parseSessionModule (moduleNameString (ms_mod_name summary)) of
      Just selected -> smKind selected /= ValMod
      Nothing -> True
    lexical _ = True
    visit seen [] = seen
    visit seen (key:rest)
      | key `Set.member` seen = visit seen rest
      | key `Set.member` known = visit (Set.insert key seen) rest
      | otherwise = case Map.lookup key nodes of
          Just node | lexical node -> visit (Set.insert key seen)
            (Set.toList (Map.findWithDefault Set.empty key dependencies) ++ rest)
          _ -> visit seen rest
    retainHomes _ table [] = pure table
    retainHomes seen table (owner:pending)
      | owner `Set.member` seen = retainHomes seen table pending
      | otherwise = do
          let candidates = catMaybes
                [ lookupHpt homes (moduleName owner)
                , lookupHpt (hsc_HPT environment) (moduleName owner)
                ]
          home <- case candidates of
            [] -> do
              emitWorldAcquisitionRejection "private Original interface dependency"
                (moduleNameString (moduleName owner)) "completed compiler home is absent"
              throwIO WorldCellCorrupt
            selected:others -> do
              unless (all (sameWorldCellHome selected) others) (throwIO WorldCellCorrupt)
              pure selected
          unless (mi_module (hm_iface home) == owner
            && moduleUnit owner == homeUnitAsUnit (hsc_home_unit environment)) (throwIO WorldCellCorrupt)
          forM_ (lookupHpt table (moduleName owner)) $ \previous ->
            unless (sameWorldCellHome previous home) (throwIO WorldCellCorrupt)
          let required = [mkModule (stringToUnit unit) (mkModuleName name)
                | (unit,name) <- homeInterfaceUsageOwners environment (hm_iface home)]
          retainHomes (Set.insert owner seen) (addToHpt table (moduleName owner) home)
            (required ++ pending)
    -- These retained nodes are traversal metadata, including SOURCE/boot
    -- edges. They never enter pepLoadGraph/pepSummaries, which retain the
    -- raw current-source scheduling graph. Only demanded ordinary interface nodes
    -- acquire physical views during the phase's lexical transition.
    virtualize selected (ModuleNode originalEdges summary) =
      let owner = ms_mod summary
          artifact = ExactIfaceArtifact (unitString (moduleUnit owner))
            (moduleNameString (moduleName owner))
            ("<private-world-prefix>/" ++ moduleNameString (moduleName owner) ++ ".hi") "" []
          location = ms_location (exactInterfaceSummary environment artifact)
          imported = Set.fromList (sourceImportNodeKeys summary) `Set.intersection` selected
          edges = Set.toList (Set.fromList originalEdges `Set.union` imported)
      in ModuleNode edges summary
        {ms_location=location, ms_parsed_mod=Nothing, ms_hspp_file=ml_hi_file location, ms_hspp_buf=Nothing}
    virtualize _ node = node

advanceWorldCellPrefix :: CompilerExecutor -> WorldInputFacts -> WorldCellPrepareRequest -> Int -> CellSourcePlan
  -> PreparedPipelineResult -> WorldCompilerCompletion -> FinalizedSourceDependencies
  -> Map.Map Name FinalizedSourceDependencies -> Map.Map (String,String) CanonicalInterfaceProof -> WorldCellPrefix -> IO WorldCellPrefix
advanceWorldCellPrefix executor facts question offset current result completion sources outputs certified
    (WorldCellPrefix cursor homes graph dependencies inventories scope inherited _) = do
  let environment = prHscEnv (pprPipelineResult result)
      captures = prProducedSessionInterfaces (pprPipelineResult result)
  slotByModule <- foldM (\known (ordinal,slot) -> do
    let owners = case slot of
          PlannedPrologue value -> [SessionModule LibMod (Generation value)]
          PlannedDeclaration value -> [SessionModule LibMod (Generation value)]
          PlannedBind value -> [SessionModule ValMod (Generation value)]
          PlannedExpression -> []
    foldM (\selected owner -> do
      when (Map.member owner selected) (throwIO WorldCellCorrupt)
      pure (Map.insert owner ordinal selected)) known owners) Map.empty (worldCellPrepareSlots question)
  additions <- fmap concat $ forM captures $ \capture -> do
    let (owner,body) = capturedSessionInterfaceBody capture
        (_,selected) = capturedSessionCompilerProduct capture
    unless (mi_module (hm_iface selected) == owner) (throwIO WorldCellCorrupt)
    selectedModule <- maybe (throwIO WorldCellCorrupt) pure
      (parseSessionModule (moduleNameString (moduleName owner)))
    generation <- case selectedModule of
      SessionModule ValMod (Generation value) -> pure value
      _ -> throwIO WorldCellCorrupt
    ordinal <- maybe (throwIO WorldCellCorrupt) pure (Map.lookup selectedModule slotByModule)
    unless (fromIntegral ordinal >= offset && fromIntegral ordinal < offset + length (cellPlanItems current)) (throwIO WorldCellCorrupt)
    let requirements = maybe [] (\(_,_,required) -> required) (capturedSessionInterfaceEvidence capture)
        artifact = ExactIfaceArtifact (unitString (moduleUnit owner)) (moduleNameString (moduleName owner))
          (worldCellPrepareDirectory question </> "item-" ++ show ordinal </> "value.hi")
          (artifactSha256 body) requirements
    forM (Set.toList (Set.fromList (concatMap availNames (mi_exports (hm_iface selected))))) $ \name -> do
      symbol <- maybe (throwIO WorldCellCorrupt) pure (nameSymbolIdentity "value" name)
      let alias = occNameString (nameOccName name)
      pure (alias,WorldStagedValue ordinal symbol (stableVarId name) (worldCellPrepareDefiningScope question) generation
        artifact capture)
  (nextHomes,nextGraph,nextInventories) <- case worldCompilerCompletionPlannedDeclaration completion of
    Nothing -> pure (homes,graph,inventories)
    Just (planned,inventory) -> do
      (retained,extended) <- retainWorldCellOriginal result completion certified homes graph planned
      pure (retained,extended,inventories ++ [inventory])
  nextScope <- updateSegmentDemandScope environment [(alias,Just (WorldPriorBinding value)) | (alias,value) <- additions] scope
  jsonOrigins <- captureCompletedJsonSourceOrigins environment certified
  nextDependencies <- borrowHeldWorldDependencies executor facts (worldCellPrepareRealization question)
    dependencies (worldCompilerCompletionDependencies completion) sources outputs jsonOrigins
  pure (WorldCellPrefix (cursor+1) nextHomes nextGraph (Just nextDependencies) nextInventories nextScope inherited WorldStagePending)

worldPreparedResult :: PipelineSelection result -> result -> Maybe PreparedPipelineResult
worldPreparedResult PreparedStg result = Just result
worldPreparedResult (PreparedProducts _) result = Just result
worldPreparedResult (PreparedSegmentProducts _ _) result = Just (preparedSegmentProducts result)
worldPreparedResult (WithTypedSegmentPreparation _ inner) result = worldPreparedResult inner result
worldPreparedResult (WithCompilerExecution _ _ inner) result = worldPreparedResult inner result
worldPreparedResult (WithPreparedModuleCompletion _ inner) result = worldPreparedResult inner result
worldPreparedResult (WithCompilerDependencyExchange _ inner) result = worldPreparedResult inner result
worldPreparedResult _ _ = Nothing

-- The private constructor keeps the origin and its seal correlated. A World
-- row CID and a captured prior-stage interface hash never share an untagged slot.
data WorldCellInputOrigin = WorldBaseInput | WorldPriorInput Word64 Word64 | WorldOperandInput
  deriving (Eq,Ord)
data WorldCellInputReference = WorldCellInputReference WorldCellInputOrigin String SymbolIdentity Word64 Word64 Word64 BS.ByteString
  deriving (Eq,Ord)

worldCellInputReferenceBinding :: WorldCellInputReference -> (SymbolIdentity,Word64)
worldCellInputReferenceBinding (WorldCellInputReference _ _ symbol _ _ generation _) = (symbol,generation)

-- Native root selection can remove compiler availability, never create a
-- reference or choose between incompatible owners of the same compiler Name.
-- Distinct consumer stages may use the same genuine earlier capture.
selectWorldCellExecutionInputReferences :: Set.Set (SymbolIdentity,Word64) -> [WorldCellInputReference]
  -> Either WorldCellRefusal [WorldCellInputReference]
selectWorldCellExecutionInputReferences needed inputs = do
  let selected = filter ((`Set.member` needed) . worldCellInputReferenceBinding) inputs
      groups = Map.fromListWith (++) [(worldCellInputReferenceBinding reference,[reference]) | reference <- selected]
      fact (WorldCellInputReference origin _ _ variable scope generation seal) =
        (case origin of WorldPriorInput producer _ -> WorldPriorInput producer 0; other -> other
        ,variable,scope,generation,seal)
  forM_ (Map.elems groups) $ \group -> case group of
    [] -> Left WorldCellCorrupt
    first:rest -> unless (all ((== fact first) . fact) rest) (Left WorldCellCorrupt)
  pure selected

encodeWorldCellInputReference :: WorldCellInputReference -> WorldEncoding.Encoding
encodeWorldCellInputReference (WorldCellInputReference origin occurrence symbol variable scope generation seal) =
  WorldEncoding.encodeListLen 7 <> (case origin of
    WorldBaseInput -> WorldEncoding.encodeListLen 1 <> WorldEncoding.encodeWord 0
    WorldOperandInput -> WorldEncoding.encodeListLen 1 <> WorldEncoding.encodeWord 2
    WorldPriorInput producer consumer -> WorldEncoding.encodeListLen 3 <> WorldEncoding.encodeWord 1
      <> WorldEncoding.encodeWord64 producer <> WorldEncoding.encodeWord64 consumer)
  <> WorldEncoding.encodeString (Text.pack occurrence) <> encodeSymbol symbol
  <> WorldEncoding.encodeWord64 variable <> WorldEncoding.encodeWord64 scope <> WorldEncoding.encodeWord64 generation
  <> WorldEncoding.encodeBytes seal

data WorldStagedValue = WorldStagedValue Word64 SymbolIdentity Word64 Word64 Word64
  ExactIfaceArtifact CapturedSessionInterface
data WorldDemandBinding = WorldBaseBinding WorldBinding | WorldPriorBinding WorldStagedValue
  | WorldOperandBinding WorldCellOperandProjection

-- Issued together from one installed interface; the Name and capture cannot
-- be supplied independently of the sealed operation input.
data WorldCellOperandProjection = WorldCellOperandProjection WorldCellOperandInputs HydratedExactInterfaces CapturedSessionInterface Name

operandAlias :: WorldCellOperandInputs -> String
operandAlias operand = case worldCellOperandExposure operand of
  WorldInputOperand -> "input"
  WorldSessionInputOperand -> "sessionInput"

worldNeedsAlias :: WorldDemandBinding -> Bool
worldNeedsAlias (WorldOperandBinding _) = False
worldNeedsAlias _ = True

-- Source-less type availability is required even when the helper is unused.
-- The exact exported Name is only a reverse demand association; no GRE or
-- executable input obligation is issued by installing this interface.
hydrateWorldCellOperand :: HydratedInterfaceClosure -> HscEnv -> Maybe WorldCellOperandInputs
  -> IO (HydratedExactInterfaces,Maybe WorldCellOperandProjection)
hydrateWorldCellOperand _ environment Nothing = do
  empty <- either throwIO pure (capturedInterfaceInputs [])
  owner <- hydrateInterfaceInputs environment empty
  pure (owner,Nothing)
hydrateWorldCellOperand prior environment (Just operand) = do
  let artifact = worldCellOperandInterface operand
  owner <- hydrateInterfaceInputsWithPrior environment prior (worldCellOperandCapturedInputs operand)
  selectedInputs <- either throwIO pure (hydratedClosureAsCapturedInputs (hydratedExactInputs owner))
  capture <- either throwIO pure (capturedSessionInterfaceFor selectedInputs artifact
    (worldCellOperandBody operand) (worldCellOperandPackages operand)) >>= maybe (throwIO WorldCellCorrupt) pure
  home <- either (const (throwIO WorldCellCorrupt)) (pure . snd) (hydratedInterfaceProduct owner artifact)
  unless (mi_module (hm_iface home) == mkModule (stringToUnit (exactUnit artifact)) (mkModuleName (exactModule artifact)))
    (throwIO WorldCellCorrupt)
  name <- case [name | exported <- mi_exports (hm_iface home),name <- availNames exported
      , nameSymbolIdentity "value" name == Just (worldBindingSymbol (worldCellOperandBinding operand))] of
    [actual] -> pure actual
    _ -> throwIO WorldCellCorrupt
  pure (owner,Just (WorldCellOperandProjection operand owner capture name))

-- The operand's held TYPE owner supplies its exact HMI, while explicit imports
-- also need the active cycle's physical view. This installs only that checked
-- row; the renamer still determines lexical names and actual value demand.
restoreWorldCellOperandFor :: CycleInterfaceViews -> SourceGraphObservation
  -> Maybe WorldCellOperandProjection -> HscEnv -> IO HscEnv
restoreWorldCellOperandFor _ _ Nothing environment = pure environment
restoreWorldCellOperandFor views observation
    (Just (WorldCellOperandProjection operand previous _ _)) environment = do
  owner <- restoreHydratedInterfaceEnvironment previous environment
  installed <- installLexicalInterfaces views owner
    (CheckedValueLexicalInputs observation (hsc_mod_graph environment)
      [worldCellOperandInterface operand])
    >>= either (throwIO . InterfaceCapturedSelectionFailure) pure
  pure (installedLexicalEnvironment installed)

restoreWorldCellOperandForPhase :: CycleInterfaceViews -> SourceGraphObservation
  -> Maybe WorldCellOperandProjection -> PhaseHomeAuthority -> IO (PhaseHomeAuthority,[HydratedExactInterfaces])
restoreWorldCellOperandForPhase _ _ Nothing authority = pure (authority,[])
restoreWorldCellOperandForPhase views observation (Just (WorldCellOperandProjection operand previous _ _)) authority = do
  owner <- restoreHydratedInterfacePhase authority previous
  advanced <- advancePhaseHomeAuthority authority owner
  installed <- installLexicalInterfaces views owner
    (CheckedValueLexicalInputs observation (hsc_mod_graph (phaEnvironment advanced)) [worldCellOperandInterface operand])
    >>= either (throwIO . InterfaceCapturedSelectionFailure) pure
  settled <- advancePhaseAuthorityEnvironment advanced (installedLexicalEnvironment installed)
  bound <- bindHydratedInterfacePhase owner (phaEnvironment settled)
  pure (settled,[bound])

worldDemandSymbol :: WorldDemandBinding -> SymbolIdentity
worldDemandSymbol (WorldBaseBinding binding) = worldBindingSymbol binding
worldDemandSymbol (WorldOperandBinding (WorldCellOperandProjection operand _ _ _)) = worldBindingSymbol (worldCellOperandBinding operand)
worldDemandSymbol (WorldPriorBinding (WorldStagedValue _ symbol _ _ _ _ _)) = symbol
worldDemandGeneration :: WorldDemandBinding -> Word64
worldDemandGeneration (WorldBaseBinding binding) = worldBindingGeneration binding
worldDemandGeneration (WorldOperandBinding (WorldCellOperandProjection operand _ _ _)) = worldBindingGeneration (worldCellOperandBinding operand)
worldDemandGeneration (WorldPriorBinding (WorldStagedValue _ _ _ _ generation _ _)) = generation
worldDemandArtifact :: WorldDemandBinding -> ExactIfaceArtifact
worldDemandArtifact (WorldBaseBinding binding) = worldBindingInterfaceArtifact binding
worldDemandArtifact (WorldOperandBinding (WorldCellOperandProjection operand _ _ _)) = worldCellOperandInterface operand
worldDemandArtifact (WorldPriorBinding (WorldStagedValue _ _ _ _ _ artifact _)) = artifact

-- Acquisition owns immutable products and the actual checked allocations.
-- Each target visit selects those products in its current compiler phase,
-- installs its lexical inputs, then resolves aliases from the selected handle.
data AcquiredWorldTargetInputs = AcquiredWorldTargetInputs
  { awtiBindings :: [(String,WorldDemandBinding)]
  , awtiConsumer :: Int
  , awtiTypeInputs :: [WorldTypeClosureEntry]
  , awtiHydratedInterfaces :: HydratedExactInterfaces
  , awtiCaptures :: [CapturedSessionInterface]
  }

data WorldCellResolvedInputs = WorldCellResolvedInputs
  { worldResolvedAcquired :: AcquiredWorldTargetInputs
  , worldResolvedAliases :: CompletedValueAliases
  , worldResolvedSelectedPhase :: HydratedExactInterfaces
  }

worldResolvedTypes :: WorldCellResolvedInputs -> [WorldTypeClosureEntry]
worldResolvedTypes = awtiTypeInputs . worldResolvedAcquired

worldResolvedCaptures :: WorldCellResolvedInputs -> [CapturedSessionInterface]
worldResolvedCaptures = awtiCaptures . worldResolvedAcquired

acquiredWorldInputGenerations :: AcquiredWorldTargetInputs -> Map.Map SymbolIdentity Word64
acquiredWorldInputGenerations acquired = Map.fromList
  [(worldDemandSymbol binding,worldDemandGeneration binding) | (_,binding) <- awtiBindings acquired]

worldResolvedGenerations :: WorldCellResolvedInputs -> Map.Map SymbolIdentity Word64
worldResolvedGenerations = acquiredWorldInputGenerations . worldResolvedAcquired

worldResolvedReferences :: WorldCellResolvedInputs -> [WorldCellInputReference]
worldResolvedReferences resolved = map reference (awtiBindings acquired)
  where
    acquired = worldResolvedAcquired resolved
    consumer = awtiConsumer acquired
    reference (name,WorldBaseBinding binding) = WorldCellInputReference WorldBaseInput name
      (worldBindingSymbol binding) (worldBindingSessionVar binding) (worldBindingScope binding)
      (worldBindingGeneration binding) (worldBindingRowFactCID (worldBindingRow binding))
    reference (name,WorldOperandBinding (WorldCellOperandProjection operand _ _ _)) = let binding = worldCellOperandBinding operand in
      WorldCellInputReference WorldOperandInput name
        (worldBindingSymbol binding) (worldBindingSessionVar binding) (worldBindingScope binding)
        (worldBindingGeneration binding) (worldBindingRowFactCID (worldBindingRow binding))
    reference (name,WorldPriorBinding (WorldStagedValue producer symbol variable scope generation _ capture)) =
      WorldCellInputReference (WorldPriorInput producer (fromIntegral consumer)) name symbol variable scope generation
        (SHA256.hash (snd (capturedSessionInterface capture)))

resolveWorldTargetAliases :: AcquiredWorldTargetInputs -> HydratedExactInterfaces -> HydratedExactInterfaces -> IO WorldCellResolvedInputs
resolveWorldTargetAliases acquired selected phase = do
  let requested = [(name,worldDemandSymbol binding,worldDemandArtifact binding)
        | (name,binding) <- awtiBindings acquired,worldNeedsAlias binding]
  aliases <- hydrateCompletedValueAliases requested selected >>= either reject pure
  pure WorldCellResolvedInputs
    { worldResolvedAcquired=acquired {awtiHydratedInterfaces=selected},worldResolvedAliases=aliases
    , worldResolvedSelectedPhase=phase }
  where
    reject reason = emitWorldAcquisitionRejection "world value phase binding" "<target input projection>" reason
      >> throwIO WorldCellCorrupt

data WorldSourceDemand = WorldCellInputDemand | WorldObservationInputDemand

acquireWorldCellInputs :: WS.WorldSources -> WorldInputReader -> WorldInputFacts -> IORef HydratedInterfaceClosure -> FilePath -> Int -> Set.Set (String,String)
  -> PhaseHomeAuthority -> Map.Map (String,String) CanonicalInterfaceAdmission -> CapturedInterfaceInputs -> SegmentDemandScope WorldDemandBinding -> ParsedModuleDemand -> WorldSourceDemand
  -> IO (PhaseHomeAuthority,AcquiredWorldTargetInputs)
acquireWorldCellInputs namespace owner facts accumulated path consumer sourceOwners authority admitted capturedInterfaces scope parsedDemand mode = do
  let environment = phaEnvironment authority
  demand <- moduleInputOccurrencesWithBash (CapturedSources namespace) environment admitted capturedInterfaces scope parsedDemand
  demanded <- either (\failure -> case failure of
    InputDemandRenameRejected diagnostics -> throwIO (SourceDiagnostics diagnostics)
    _ -> do
      emitWorldAcquisitionRejection "world cell demand" path (show failure)
      case mode of
        WorldCellInputDemand -> throwIO WorldCellUnsupported
        WorldObservationInputDemand -> throwIO (SourceRejection (show failure))) pure demand
  let reject :: String -> IO value
      reject reason = emitWorldAcquisitionRejection "world value import" path reason >> throwIO WorldCellCorrupt
  readback <- readWorldBindingInputs owner environment facts [name | (name,WorldBaseBinding _) <- demanded]
  (selectedBindings,bodies,typeInputs) <- either reject pure readback
  private <- readIORef accumulated
  privateInputs <- either throwIO pure (hydratedClosureAsCapturedInputs private)
  let inputs = demanded
      prior = [value | (_,WorldPriorBinding value) <- inputs]
      operands = [value | (_,WorldOperandBinding value) <- inputs]
      typeContributions = typeInputs:[worldCellOperandTypes value | WorldCellOperandProjection value _ _ _ <- operands]
  allTypes <- either reject pure (mergeWorldTypeInputs
    (map snd selectedBindings ++ [worldCellOperandBinding value | WorldCellOperandProjection value _ _ _ <- operands])
    typeContributions)
  unless (all (\(WorldStagedValue producer _ _ _ _ _ _) -> producer < fromIntegral consumer) prior)
    (reject "prior value is not before the consuming stage")
  -- Value owners must never be source summaries: adding their retained policy
  -- at the target cannot change a dependency's earlier memo fingerprint.
  unless (all (\(verified,_) -> let (artifact,_) = verifiedExactInterface verified in (exactUnit artifact,exactModule artifact) `Set.notMember` sourceOwners) bodies
      && all (\(_,binding) -> let symbol = worldDemandSymbol binding
        in (Text.unpack (symbolUnit symbol),Text.unpack (symbolModule symbol)) `Set.notMember` sourceOwners) inputs)
    (reject "selected value owner is also a source module")
  primaryTypes <- either throwIO pure (capturedInterfaceInputs
    ([worldTypeEntryVerifiedInterface entry | entry <- Map.elems allTypes] ++ map fst bodies))
  let privateRequirements = Set.toAscList (Set.fromList (concatMap (exactRequirements . worldDemandArtifact . snd) inputs))
      knownPrimary = Set.fromList [(exactUnit artifact,exactModule artifact)
        | entry <- Map.elems allTypes,let artifact = worldTypeEntryArtifact entry]
  let privateOwners = Set.fromList [(exactUnit artifact,exactModule artifact)
        | product' <- verifiedInterfaceProducts privateInputs,let (artifact,_) = verifiedExactInterface product']
  forM_ privateRequirements $ \required ->
    unless (required `Set.member` knownPrimary || required `Set.member` privateOwners)
      (throwIO (InterfaceInputMissing required))
  priorTypes <- either throwIO pure (selectCapturedInterfaceOwners privateInputs
    (Set.toAscList ((Set.fromList privateRequirements `Set.union` knownPrimary) `Set.intersection` privateOwners)))
  available <- either throwIO pure (mergeCapturedInterfaceInputs [primaryTypes,priorTypes])
  typeOwner <- hydrateInterfaceInputsWithPriorForPhase authority private available
  typeAuthority <- advancePhaseHomeAuthority authority typeOwner
  let withTypes = hydratedExactEnvironment typeOwner
      priorCaptures = [capture | WorldStagedValue _ _ _ _ _ _ capture <- prior]
      operandCaptures = [capture | WorldCellOperandProjection _ _ capture _ <- take 1 operands]
  selectedInputs <- either throwIO pure (hydratedClosureAsCapturedInputs (hydratedExactInputs typeOwner))
  selectedCaptures <- forM bodies $ \(verified,packages) -> do
    let (artifact,_) = verifiedExactInterface verified
    either throwIO pure (capturedSessionInterfaceFor selectedInputs artifact (verifiedExactInterfaceBody verified) packages)
      >>= maybe (throwIO WorldCellCorrupt) pure
  let captures = selectedCaptures ++ priorCaptures ++ operandCaptures
      selectedArtifacts = [worldDemandArtifact binding | (_,binding) <- inputs]
      capturedRows = [(artifact,capture) | artifact <- selectedArtifacts, capture <- captures
        , let (module',_) = capturedSessionInterfaceBody capture
        , (unitString (moduleUnit module'),moduleNameString (moduleName module'))
            == (exactUnit artifact,exactModule artifact)]
  captured <- captureCompletedInterfaceInputs withTypes (hydratedExactInputs typeOwner) capturedRows []
  hydratedOwner <- installCompletedInterfaceInputsForPhase typeAuthority captured
  selectedAuthority <- advancePhaseHomeAuthority typeAuthority hydratedOwner
  accumulateHydratedInterfaces accumulated captured
  let acquired = AcquiredWorldTargetInputs
        { awtiBindings=inputs,awtiConsumer=consumer,awtiTypeInputs=Map.elems allTypes
        , awtiHydratedInterfaces=hydratedOwner,awtiCaptures=captures }
      generations = acquiredWorldInputGenerations acquired
  unless (all (\(_,binding) -> Map.lookup (worldDemandSymbol binding) generations == Just (worldDemandGeneration binding)) inputs)
    (throwIO WorldCellCorrupt)
  pure (selectedAuthority,acquired)

closedWorldCellPurpose :: CompilePurpose -> Bool
closedWorldCellPurpose (GeneratedScaffoldCompile _
    (GeneratedInstanceCheck _ (TypedSegmentCompile _ _ (WorldSegmentCompile)))) = True
closedWorldCellPurpose (GeneratedScaffoldCompile _
    (GeneratedInstanceCheck _ (WorldPlannedDeclarationCompile _))) = True
closedWorldCellPurpose _ = False

-- Executable seals come from the same module-version owner as the products.
-- Timestamps associate GHC's loaded linkable with a seal; they do not prove
-- unchanged code. Keeping an inactive module also requires its old dependency
-- closure to remain compatible with every currently selected replacement.
data CompilerExecutableVersion
  = SourceExecutableVersion MemoValidity
  | OriginalExecutableVersion HomeDependencyDigest (Maybe String)
  deriving (Eq)
data CompilerInterpreterState = CompilerInterpreterState
  { compilerInterpreterEpoch :: Word64
  , compilerLoadedExecutables :: Map.Map Module CompilerExecutableContext
  }

data CompilerExecutableContext = CompilerExecutableContext
  { executableVersion :: CompilerExecutableVersion
  , executableDependencies :: Set.Set Module
  }

data CompletedModuleVersion = CompletedModuleVersion
  { completedModuleEntry :: GutsMemoEntry
  , completedModuleHome :: !HomeModInfo
  , completedModuleRecovery :: !HomeRecoverySlice
  , completedModuleEpoch :: Word64
  , completedModuleProducts :: [ModuleProduct]
  , completedModuleCapture :: !(Maybe SourceReceipt)
  }

data CompletedModuleFailure
  = CompletedModuleHomeMissing Module
  | CompletedModuleHomeMismatch Module

instance Show CompletedModuleFailure where
  show (CompletedModuleHomeMissing owner) =
    "completed source version lacks installed HOME " ++ label owner
    where label value = unitString (moduleUnit value) ++ ":" ++ moduleNameString (moduleName value)
  show (CompletedModuleHomeMismatch owner) =
    "completed source version has incompatible installed HOME " ++ label owner
    where label value = unitString (moduleUnit value) ++ ":" ++ moduleNameString (moduleName value)

instance Exception CompletedModuleFailure

-- The completion owner retains the exact installed HMI, including its lazy
-- details knot and current executable capacity. A finalized interface is not
-- a substitute for a missing or incompatible installed home.
issueCompletedModuleVersion :: HomePackageTable -> GutsMemoEntry -> PackagePreparationContext -> RecoverySnapshot
  -> Word64 -> [ModuleProduct] -> IO CompletedModuleVersion
issueCompletedModuleVersion homes entry packages snapshot epoch products = do
  home <- requireCompletedModuleHome homes entry
  pure (CompletedModuleVersion entry home (selectHomeRecoverySlice packages snapshot (payloadOwner (gmePayload entry)) products) epoch products Nothing)

requireCompletedModuleHome :: HomePackageTable -> GutsMemoEntry -> IO HomeModInfo
requireCompletedModuleHome homes entry = do
  let owner = payloadOwner (gmePayload entry)
      finalized = hm_iface (finalizedHomeModInfo (payloadFinalized (gmePayload entry)))
  home <- maybe (throwIO (CompletedModuleHomeMissing owner)) pure
    (lookupHpt homes (moduleName owner))
  let actual = hm_iface home
  unless (mi_module actual == owner && mi_module finalized == owner
      && mi_hsc_src actual == mi_hsc_src finalized
      && mi_iface_hash (mi_final_exts actual) == mi_iface_hash (mi_final_exts finalized))
    (throwIO (CompletedModuleHomeMismatch owner))
  pure home

data CompletedOriginalVersion = CompletedOriginalVersion
  { completedOriginalHome :: HomeModInfo
  , completedOriginalRecovery :: !HomeRecoverySlice
  , completedOriginalEpoch :: Word64
  }

-- Only the active attempt carries targets and a mutable memo. It is released
-- after the request; immutable dependency nodes survive independently.
newtype ActiveCompilerAttempt = ActiveCompilerAttempt
  { activeEnvironment :: HscEnv
  }

data CycleState = TransactionCycle
  { cycleInterfaceCache :: ModIfaceCache
  , cycleMemo :: IORef GutsMemo
  , cycleCandidates :: Maybe (Either String CapturedCandidateManifest)
  , cycleSourceVersions :: WorldModuleVersions
  -- Ordinary products are candidates only after current World source admission.
  -- They never enter the World's committed inventory without normal completion.
  , cycleFallbackSourceVersions :: WorldModuleVersions
  , cycleCanonicalRecovery :: OriginalReceiver -> RecoveryWorkspace -> OriginalVersion -> IO OriginalLowering
  , cycleActivateRecovery :: Map.Map Module CompletedModuleVersion -> IO RecoveryWorkspace
  , cycleInterpreter :: IORef CompilerInterpreterState
  , cyclePackageFinder :: PackageFinderFacts
  , cycleInterpreterAttempt :: IORef InterpreterAttemptState
  }

data CompilePurpose = GeneralCompile | InspectionTypeCompile | WorldObservationCompile | CertifyHomeProductsCompile | OriginalDeclarationCompile
  | WorldPlannedDeclarationCompile PlannedDeclaration
  | WorldSegmentCompile
  | HostActivationPreviewCompile CheckedSignature
  | TypedSegmentCompile TypedSegmentPlan GeneratedSegmentOperations CompilePurpose
  | ExactScopeCompile CompilePurpose ExactScope
  | GeneratedScaffoldCompile GeneratedScaffoldRecipe CompilePurpose
  | GeneratedInstanceCheck GeneratedInstanceRecipe CompilePurpose
  deriving (Eq, Show)

data CompilePurposeConflict
  = DuplicateCompilePurposeSetting String
  | MultipleCompilePurposeLeaves
  | MissingCompilePurposeLeaf
  deriving (Eq, Show)

instance Exception CompilePurposeConflict

-- Admission normalizes the requested compile settings once. Equivalent wrapper
-- orders no longer make one nesting order a hidden contract; genuinely
-- repeated settings refuse instead of silently shadowing each other.
data CompilePurposeSettings = CompilePurposeSettings
  { settingsExactScopes :: [ExactScope]
  , settingsScaffold :: Maybe GeneratedScaffoldRecipe
  , settingsInstance :: Maybe GeneratedInstanceRecipe
  , settingsSegment :: Maybe (TypedSegmentPlan, GeneratedSegmentOperations)
  , settingsLeaf :: Maybe CompilePurpose
  }

emptyCompilePurposeSettings :: CompilePurposeSettings
emptyCompilePurposeSettings = CompilePurposeSettings [] Nothing Nothing Nothing Nothing

normalizeCompilePurpose :: CompilePurpose -> Either CompilePurposeConflict CompilePurpose
normalizeCompilePurpose purpose = rebuild =<< collect purpose emptyCompilePurposeSettings
  where
    collect (ExactScopeCompile inner scope) settings = collect inner settings
      { settingsExactScopes = settingsExactScopes settings ++ [scope] }
    collect (GeneratedScaffoldCompile recipe inner) settings
      | isJust (settingsScaffold settings) =
          Left (DuplicateCompilePurposeSetting "GeneratedScaffoldCompile")
      | otherwise = collect inner settings { settingsScaffold = Just recipe }
    collect (GeneratedInstanceCheck recipe inner) settings
      | isJust (settingsInstance settings) =
          Left (DuplicateCompilePurposeSetting "GeneratedInstanceCheck")
      | otherwise = collect inner settings { settingsInstance = Just recipe }
    collect (TypedSegmentCompile plan operations inner) settings
      | isJust (settingsSegment settings) =
          Left (DuplicateCompilePurposeSetting "TypedSegmentCompile")
      | otherwise = collect inner settings { settingsSegment = Just (plan,operations) }
    collect leaf settings = case settingsLeaf settings of
      Nothing -> Right settings { settingsLeaf = Just leaf }
      Just _ -> Left MultipleCompilePurposeLeaves
    rebuild settings = do
      leaf <- maybe (Left MissingCompilePurposeLeaf) Right (settingsLeaf settings)
      let segment = case settingsSegment settings of
            Nothing -> leaf
            Just (plan,operations) -> TypedSegmentCompile plan operations leaf
          instanceCheck = maybe segment (\recipe -> GeneratedInstanceCheck recipe segment)
            (settingsInstance settings)
          scaffold = maybe instanceCheck (\recipe -> GeneratedScaffoldCompile recipe instanceCheck)
            (settingsScaffold settings)
      pure (foldr (\scope inner -> ExactScopeCompile inner scope) scaffold
        (settingsExactScopes settings))

generatedInstanceRecipe :: CompilePurpose -> Maybe GeneratedInstanceRecipe
generatedInstanceRecipe (TypedSegmentCompile _ _ inner) = generatedInstanceRecipe inner
generatedInstanceRecipe (GeneratedInstanceCheck recipe _) = Just recipe
generatedInstanceRecipe (GeneratedScaffoldCompile _ inner) = generatedInstanceRecipe inner
generatedInstanceRecipe (ExactScopeCompile inner _) = generatedInstanceRecipe inner
generatedInstanceRecipe _ = Nothing

-- A request supplies its admitted baseline; an inner ordered-cell stage may
-- carry a scope extended with freshly admitted originals from that request.
purposeExactScope :: CompilePurpose -> Maybe ExactScope
purposeExactScope (TypedSegmentCompile _ _ inner) = purposeExactScope inner
purposeExactScope (GeneratedInstanceCheck _ inner) = purposeExactScope inner
purposeExactScope (GeneratedScaffoldCompile _ inner) = purposeExactScope inner
purposeExactScope (ExactScopeCompile inner scope) = purposeExactScope inner <|> Just scope
purposeExactScope _ = Nothing

generatedRecipe :: CompilePurpose -> Maybe GeneratedScaffoldRecipe
generatedRecipe (TypedSegmentCompile _ _ inner) = generatedRecipe inner
generatedRecipe (GeneratedScaffoldCompile recipe _) = Just recipe
generatedRecipe (ExactScopeCompile inner _) = generatedRecipe inner
generatedRecipe (GeneratedInstanceCheck _ inner) = generatedRecipe inner
generatedRecipe _ = Nothing

originalPurpose :: CompilePurpose -> CompilePurpose
originalPurpose (TypedSegmentCompile _ _ inner) = originalPurpose inner
originalPurpose (GeneratedScaffoldCompile _ inner) = originalPurpose inner
originalPurpose (ExactScopeCompile inner _) = originalPurpose inner
originalPurpose (GeneratedInstanceCheck _ inner) = originalPurpose inner
originalPurpose (WorldPlannedDeclarationCompile _) = OriginalDeclarationCompile
originalPurpose purpose = purpose

typedPurposePlan :: CompilePurpose -> Maybe TypedSegmentPlan
typedPurposePlan (TypedSegmentCompile plan _ _) = Just plan
typedPurposePlan (GeneratedInstanceCheck _ inner) = typedPurposePlan inner
typedPurposePlan (GeneratedScaffoldCompile _ inner) = typedPurposePlan inner
typedPurposePlan (ExactScopeCompile inner _) = typedPurposePlan inner
typedPurposePlan _ = Nothing

-- Only this actual pipeline entry issues scoped import prerequisites. The
-- captured route is explicit: ordinary CPP is classified from its driver;
-- generated syntax must correspond to its immutable origin census.
scopedImportAdmission
  :: PipelineVariant -> Word64 -> Maybe String -> Module -> ModSummary
  -> ImportAdmissionContext -> Ghc ScopedImportAdmission
scopedImportAdmission variant request incarnation root summary context = do
  label <- maybe (liftIO (fail "import admission root lacks a source path"))
    pure (ml_hs_file (ms_location summary))
  capturedRoot <- liftIO (capturedImportRoot variant label)
  path <- liftIO (maybe (canonicalizePath label) (pure . WS.sourceLabel) capturedRoot)
  captured <- case pvImportCapture variant of
    OrdinaryRootImports -> liftIO $ case capturedRoot of
      Just source -> pure (OrdinaryImportCapture (WorldImportSource source))
      Nothing -> do
        bytes <- BS.readFile path
        pure (OrdinaryImportCapture (PhysicalImportSource (captureArtifactBytes bytes) (fingerprintByteString bytes)))
    GeneratedRootImports recipe -> case pvWorldSources variant of
      Just (WorldSourceInputBasis {wsibDemand=demand}) -> do
        let whole = moduleDemandCapturedImports demand
            source = capturedGeneratedImportSource whole
        unless (capturedGeneratedScaffoldPath source == path) $
          liftIO (fail "generated import admission belongs to another root")
        pure (GeneratedImportCapture whole)
      Nothing -> liftIO $ do
        source <- captureGeneratedScaffoldSource recipe path >>= either fail pure
        whole <- either fail pure (parseCapturedGeneratedImports (ms_hspp_opts summary) source)
        pure (GeneratedImportCapture whole)
  let observed = case captured of
        OrdinaryImportCapture (PhysicalImportSource _ fingerprint) -> fingerprint
        OrdinaryImportCapture (WorldImportSource source) -> WS.sourceFingerprint source
        GeneratedImportCapture whole -> fingerprintByteString
          (capturedGeneratedScaffoldBytes (capturedGeneratedImportSource whole))
  unless (ms_mod summary == root && ms_hs_hash summary == observed) $
    liftIO (fail "import admission root differs from its captured source")
  pure (ScopedImportAdmission captured context
    (ImportAttempt request incarnation root path observed))

-- A label stays in the captured namespace even if the driver presents a
-- different path. Physical roots retain the canonical path comparison.
importDriverPath :: CapturedImportAdmission -> FilePath -> IO FilePath
importDriverPath (OrdinaryImportCapture (WorldImportSource _)) = pure
importDriverPath _ = canonicalizePath

-- This is the driver's actual parse, not a caller-provided AST plus labels.
-- Current-source qualification consumes this matched syntax and its origins.
-- Exact selected owners are resolved later, after selective interface hydration.
matchImportAdmission :: ScopedImportAdmission -> ParsedModule -> HscEnv -> IO MatchedImportDriver
matchImportAdmission scoped@(ScopedImportAdmission captured _
    (ImportAttempt _ _ root path fingerprint)) parsed environment = do
  actualPath <- traverse (importDriverPath captured) (ml_hs_file (ms_location summary))
  unless (ms_mod summary == root && ms_hs_hash summary == fingerprint && actualPath == Just path) $
    fail "import driver belongs to another captured root"
  (driver,origins) <- case captured of
    GeneratedImportCapture whole -> do
      driver <- either (fail . show) pure (matchDriverImports (capturedGeneratedImportSyntax whole) parsed)
      pure (driver,[(importOccurrenceId (capturedGeneratedImportOccurrenceSyntax occurrence),
        capturedGeneratedImportOccurrenceOrigin occurrence)
        | occurrence <- capturedGeneratedImportOccurrences whole])
    OrdinaryImportCapture _ -> do
      syntax <- either (fail . show) pure (captureImportSyntax (pm_parsed_source parsed))
      driver <- either (fail . show) pure (matchDriverImports syntax parsed)
      pure (driver,[(importOccurrenceId occurrence,AuthoredCurrent)
        | occurrence <- driverImportOccurrences driver])
  let declarations = hsmodImports (unLoc (pm_parsed_source parsed))
      occurrences = driverImportOccurrences driver
  unless (length declarations == length occurrences && length declarations == length origins) $
    fail "resolved import occurrence census is incomplete"
  selected <- forM (zip occurrences declarations) $ \(occurrence,located) -> do
    let declaration = unLoc located
        name = unLoc (ideclName declaration)
        raw = ideclPkgQual declaration
        qualifier = renameRawPkgQual (hsc_unit_env environment) name raw
        identity = importOccurrenceId occurrence
    origin <- maybe (fail "resolved import lost its captured origin") pure (lookup identity origins)
    pure (ImportDriverOccurrence identity origin name raw qualifier
      (ideclSource declaration == IsBoot))
  -- An implicit Prelude is selected by the actual driver summary even though
  -- it has no written declaration. The refiner may materialize only this exact
  -- ordinary import, not a new ambient namesake.
  implicit <- if any (\located -> unLoc (ideclName (unLoc located)) == mkModuleName "Prelude") declarations
    then pure []
    else fmap concat $ forM [(qualifier,name) | (qualifier,name) <- ms_textual_imps summary
        , unLoc name == mkModuleName "Prelude"] $ \(qualifier,name) -> do
      pure [ImportDriverOccurrence SyntheticPreludeId AuthoredCurrent
        (unLoc name) NoRawPkgQual qualifier False]
  pure (MatchedImportDriver scoped driver (selected ++ implicit) Nothing)
  where summary = pm_mod_summary parsed

matchedImportDriver :: MatchedImportDriver -> ParsedModule
matchedImportDriver (MatchedImportDriver _ driver _ _) = driverParsedModule driver

generatedImportDriver :: MatchedImportDriver -> Either String (CapturedGeneratedImports, DriverImportSyntax)
generatedImportDriver (MatchedImportDriver (ScopedImportAdmission capture _ _) driver _ _) = case capture of
  GeneratedImportCapture whole -> Right (whole,driver)
  OrdinaryImportCapture{} -> Left "generated import authority lacks its captured generated root"

capturedImportIntents :: CapturedGeneratedImports -> Either String [ImportIntent]
capturedImportIntents whole = do
  let declarations = hsmodImports (unLoc (capturedParsedSource (capturedGeneratedImportSyntax whole)))
      occurrences = capturedGeneratedImportOccurrences whole
  unless (length declarations == length occurrences)
    (Left "captured import origin association is incomplete")
  pure [case capturedGeneratedImportOccurrenceOrigin occurrence of
      AuthoredCurrent -> AuthoredSourceImport (unLoc (ideclName declaration)) (ideclPkgQual declaration)
      InheritedLexical -> InheritedLexicalImport
      ProtectedCompiler -> ProtectedCompilerImport
      ProtectedTemplate -> ProtectedCompilerImport
    | (located,occurrence) <- zip declarations occurrences,let declaration = unLoc located]

matchedImportIntents :: MatchedImportDriver -> [ImportIntent]
matchedImportIntents (MatchedImportDriver (ScopedImportAdmission OrdinaryImportCapture{} _ _) _ _ _) = []
matchedImportIntents (MatchedImportDriver _ _ selected _) =
  [case origin of
    AuthoredCurrent -> AuthoredSourceImport requested raw
    InheritedLexical -> InheritedLexicalImport
    ProtectedCompiler -> ProtectedCompilerImport
    ProtectedTemplate -> ProtectedCompilerImport
  | ImportDriverOccurrence _ origin requested raw _ _ <- selected]

-- Root-specific compiler planning borrows the same parsed body. A changed
-- root summary refuses instead of silently substituting another parse.
parseModuleWithImportRoot :: (FilePath -> IO FilePath) -> Maybe ParsedModule -> ModSummary -> Ghc ParsedModule
parseModuleWithImportRoot resolvePath owned summary = case owned of
  Just parsed | ms_mod (pm_mod_summary parsed) == ms_mod summary
      && ms_hsc_src (pm_mod_summary parsed) == ms_hsc_src summary -> do
    let admitted = pm_mod_summary parsed
    oldPath <- liftIO (traverse resolvePath (ml_hs_file (ms_location admitted)))
    newPath <- liftIO (traverse resolvePath (ml_hs_file (ms_location summary)))
    unless (oldPath == newPath && ms_hs_hash admitted == ms_hs_hash summary
        && sameImportSourcePolicy (ms_hspp_opts admitted) (ms_hspp_opts summary)) $
      liftIO (fail "compiler planning changed its owned import root")
    pure parsed
  _ -> parseModule summary

-- The closed purpose recipe consumes its own matched driver. Every narrowed
-- or qualified child must still resolve to that parent's exact selected Module;
-- ambient Finder state cannot replace an earlier choice with a namesake.
prepareImportAdmission :: PipelineVariant -> Map.Map (String,String) CanonicalInterfaceAdmission -> ModuleName -> HscEnv -> ModSummary
  -> CheckedValueImportAuthority -> MatchedImportDriver -> IO PreparedImportAdmission
prepareImportAdmission variant canonicalAdmissions target environment actual checkedValues matched@(MatchedImportDriver
    (ScopedImportAdmission captured context (ImportAttempt _ _ root path fingerprint)) driver demands _) = do
  actualPath <- traverse (importDriverPath captured) (ml_hs_file (ms_location actual))
  let admitted = pm_mod_summary (driverParsedModule driver)
  unless (ms_mod actual == root && ms_hs_hash actual == fingerprint
      && actualPath == Just path && sameImportSourcePolicy (ms_hspp_opts actual) (ms_hspp_opts admitted)) $
    fail "import frontend differs from its resolved root or source policy"
  selected <- forM demands $ \(ImportDriverOccurrence identity origin requested raw qualifier boot) -> do
    found <- findImportedModule environment requested qualifier
    owner <- case found of
      Found _ owner -> pure owner
      -- A written import in ordinary source has no preselected owner.
      -- Finder uses doesFileExist, which conflates an absent source with
      -- a failed lookup. Only confirmed absence is a source diagnostic.
      NotFound {fr_paths=paths}
        | OrdinaryImportContext <- context
        , OrdinaryImportCapture PhysicalImportSource{} <- captured
        , NoPkgQual <- qualifier, not boot
        , requested `notElem` pvDownsweepExcludes variant
        , isCleanModuleLookupMiss found, not (null paths)
        , Just occurrence <- find ((== identity) . importOccurrenceId) (driverImportOccurrences driver) -> do
            absent <- revalidateDependencyResolutions [DependencyResolution
              { dependencyResolutionQualifier = dependencyQualifier qualifier
              , dependencyResolutionModule = moduleNameString requested
              , dependencyResolutionBoot = boot
              , dependencyResolutionSelected = Nothing
              , dependencyResolutionPaths = map LiteralCandidate paths
              }]
            unless absent (fail "import resolution changed after Finder lookup")
            throwOneError (noModError environment (importOccurrenceSpan occurrence) requested found)
      _ -> do
        let detail = boundedDiagnosticText 4096 ("import frontend lacks its admitted selected module: "
              ++ moduleNameString requested ++ " (" ++ show (dependencyQualifier qualifier) ++ ")")
        if isWorldCell variant then do
          emitWorldAcquisitionRejection "world import resolution" path detail
          throwIO WorldCellUnavailable
        else fail detail
    when (admitsCheckedValueImport checkedValues owner) $ do
      when boot (fail "checked value import cannot select a boot interface")
      case lookupHpt (hsc_HPT environment) (moduleName owner) of
        Just home | mi_module (hm_iface home) == owner -> pure ()
        _ -> fail "checked value import lacks its installed selected interface"
    pure (ResolvedImportOccurrence identity origin requested raw qualifier boot owner)
  let activeDriver = case driver of
        DriverImportSyntax capture parsed occurrences ->
          DriverImportSyntax capture (parsed {pm_mod_summary=actual}) occurrences
      activeMatched = case matched of
        MatchedImportDriver scoped _ imports sourceSelection ->
          MatchedImportDriver scoped activeDriver imports sourceSelection
      resolved = ResolvedImportAdmission activeMatched selected
  native <- pvTransformParsed variant (pvWorldSources variant) canonicalAdmissions target environment actual
    (unannotatedModule (beginImportRefinement activeDriver))
  let occurrences = refinedImportOccurrences (nativeImportSyntax native)
      declarations = hsmodImports (unLoc (pm_parsed_source (nativeParsedModule native)))
  unless (length occurrences == length declarations) (fail "prepared import census is incomplete")
  forM_ (zip occurrences declarations) $ \(occurrence,located) -> do
    let declaration = unLoc located
        name = unLoc (ideclName declaration)
        qualifier = renameRawPkgQual (hsc_unit_env environment) name (ideclPkgQual declaration)
    found <- findImportedModule environment name qualifier
    owner <- case found of
      Found _ owner -> pure owner
      _ -> fail "prepared import lost its resolved module"
    case importOccurrenceRoot (importOccurrenceId occurrence) of
      SyntheticPreludeRoot -> case [expected | ResolvedImportOccurrence SyntheticPreludeId _ requested _ raw _ expected <- selected
          , requested == name, raw == qualifier] of
        [expected] | expected == owner -> pure ()
        _ -> fail "synthetic Prelude changed its selected driver module"
      _ -> case [expected | ResolvedImportOccurrence identity _ _ _ _ _ expected <- selected
          , identity == rootImportId (importOccurrenceRoot (importOccurrenceId occurrence))] of
        [expected] | expected == owner -> pure ()
        _ -> fail "prepared import changed its selected owner"
  pure (PreparedImportAdmission resolved actual native checkedValues)

preparedImportModule :: PreparedImportAdmission -> NativeParsedModule
preparedImportModule (PreparedImportAdmission _ _ native _) = native

recordImportFrontend :: IORef (Maybe PreparedImportAdmission) -> Maybe PreparedImportAdmission
  -> TcGblEnv -> IO ()
recordImportFrontend _ Nothing _ = pure ()
recordImportFrontend ref (Just prepared@(PreparedImportAdmission
    (ResolvedImportAdmission (MatchedImportDriver (ScopedImportAdmission _ _ (ImportAttempt _ _ root _ _)) _ _ _) _) _ _ _)) checked = do
  unless (tcg_mod checked == root) (fail "successful import frontend has another root")
  writeIORef ref (Just prepared)

-- Only the successful current attempt reaches this terminal projection. It
-- derives roles and authored decisions from the selected occurrences already
-- checked by the frontend; no Finder resolution happens after completion.
completeImportAdmission :: PreparedImportAdmission -> [(String,String,Bool,String)]
  -> IO CompletedImportAdmission
completeImportAdmission (PreparedImportAdmission (ResolvedImportAdmission
    (MatchedImportDriver (ScopedImportAdmission captured context attempt@(ImportAttempt _ _ root path fingerprint))
      _ _ sourceSelection) selected) _ _ checkedValues) consumedHome = do
  let recheck bytes = do
        current <- BS.readFile path
        unless (current == bytes && fingerprintByteString current == fingerprint) $
          fail "completed import source changed after its frontend"
        pure bytes
  bytes <- case captured of
    GeneratedImportCapture whole -> do
      let source = capturedGeneratedImportSource whole
      case capturedResidentBody source of
        Nothing -> recheck (capturedGeneratedScaffoldBytes source)
        Just body -> do
          unless (capturedGeneratedScaffoldPath source == path && fingerprintByteString (artifactBytes body) == fingerprint)
            (throwIO WorldCellCorrupt)
          pure (artifactBytes body)
    OrdinaryImportCapture (PhysicalImportSource body _) -> recheck (artifactBytes body)
    OrdinaryImportCapture (WorldImportSource source) -> do
      unless (WS.sourceLabel source == path && WS.sourceFingerprint source == fingerprint) $
        throwIO WorldQueryCorrupt
      pure (WS.sourceBytes source)
  let role AuthoredCurrent = 1
      role InheritedLexical = 2
      role ProtectedCompiler = 4
      -- The World consumer retains only roots seen in the checker itself.
      -- Preserve compiler protection and overlapping authored/lexical roles.
      role ProtectedTemplate = case context of
        WorldImportContext{} -> 4 .|. 8
        _ -> 4
      syntax = [((renderDependencyQualifier (dependencyQualifier qualifier),moduleNameString requested,boot),role origin)
        | ResolvedImportOccurrence _ origin requested _ qualifier boot _ <- selected]
      home = [((renderDependencyQualifier (dependencyQualifier qualifier),moduleNameString requested,boot,unitString (moduleUnit owner)),role origin,owner)
        | ResolvedImportOccurrence _ origin requested _ qualifier boot owner <- selected
        , moduleUnit owner == moduleUnit root]
      actualHome = Map.fromListWith (.|.)
        [(key,mask) | (key,mask,owner) <- home, not (admitsCheckedValueImport checkedValues owner)]
      checkedHome = Set.fromList
        [key | (key,_,owner) <- home, admitsCheckedValueImport checkedValues owner]
      consumed = Set.fromList consumedHome
      selectedSource = Map.keysSet actualHome
      overlap = Set.intersection checkedHome consumed
      refuse detail = do
        _ <- trySynchronous $ do
          logger <- readLogger "tidepool.compiler.imports"
          when (loggerEnabled logger LogWarn) $ logEvent logger LogWarn "completion_census_rejected"
            [ ("root", LogText (unitString (moduleUnit root) ++ ":" ++ moduleNameString (moduleName root)))
            , ("attempt", LogText (show attempt))
            , ("detail", LogText detail)
            , ("selected_source_count", LogInteger (fromIntegral (Set.size selectedSource)))
            , ("consumed_source_count", LogInteger (fromIntegral (Set.size consumed)))
            , ("selected_checked_count", LogInteger (fromIntegral (Set.size checkedHome)))
            , ("missing", LogText (show (take 8 (Set.toAscList (consumed Set.\\ selectedSource)))))
            , ("unexpected", LogText (show (take 8 (Set.toAscList (selectedSource Set.\\ consumed)))))
            , ("checked_source_overlap", LogText (show (take 8 (Set.toAscList overlap))))
            ]
        fail detail
  unless (Set.null overlap) $
    refuse "completed SOURCE imports overlap admitted checked value imports"
  unless (selectedSource == consumed) $
    refuse "completed HOME imports differ from their selected driver owners"
  let issued = IssuedSourceImports path bytes (SHA256.hash bytes)
        (unitString (moduleUnit root),moduleNameString (moduleName root)) syntax
        [(qualifier,name,boot,unit,mask) | ((qualifier,name,boot,unit),mask) <- Map.toAscList actualHome]
      authored = nub [(AuthoredSourceImport requested raw,dependencyQualifier qualifier,
          (unitString (moduleUnit owner),moduleNameString (moduleName owner)))
        | ResolvedImportOccurrence _ AuthoredCurrent requested raw qualifier False owner <- selected]
  pure $ case context of
    FiniteImportContext scope -> CompletedFiniteImports
      (CompletedFiniteImportAdmission scope attempt issued authored sourceSelection)
    WorldImportContext identity compiler binding _ _ -> CompletedWorldImports
      (CompletedWorldImportAdmission (WorldImportCompletionIdentity identity compiler binding) attempt issued)
    OrdinaryImportContext -> CompletedOrdinaryImports attempt

nativeParsedModuleFor :: ParsedModule -> IO NativeParsedModule
nativeParsedModuleFor parsed = do
  syntax <- either (fail . show) pure (captureImportSyntax (pm_parsed_source parsed))
  driver <- either (fail . show) pure (matchDriverImports syntax parsed)
  pure (unannotatedModule (beginImportRefinement driver))

refineOriginalDeclaration :: CompilePurpose -> HscEnv -> NativeParsedModule -> IO NativeParsedModule
refineOriginalDeclaration purpose env parsed = do
  original <- case worldPlannedDeclaration purpose of
    Just planned -> mapNativeModule (installPlannedDeclaration planned) parsed
    Nothing -> pure parsed
  refineParsedDeclarationImports env original

transformFor :: CompilePurpose -> ModuleName -> HscEnv -> ModSummary -> NativeParsedModule -> IO NativeParsedModule
transformFor GeneralCompile _ _ _ = pure
transformFor WorldSegmentCompile _ _ _ = pure
transformFor purpose@(WorldPlannedDeclarationCompile _) target env summary
  | ms_mod_name summary == target = refineOriginalDeclaration purpose env
  | otherwise = pure
transformFor OriginalDeclarationCompile target env summary
  | ms_mod_name summary == target = refineParsedDeclarationImports env
  | otherwise = pure
transformFor CertifyHomeProductsCompile _ _ _ = pure
transformFor WorldObservationCompile target env summary = transformFor InspectionTypeCompile target env summary
transformFor InspectionTypeCompile target _ summary
  | ms_mod_name summary == target = mapNativeModule (pure . normalizeInspectionWildcards)
  | otherwise = pure
transformFor (HostActivationPreviewCompile signature) target env summary
  | ms_mod_name summary == target = rewriteHostInputType env 1 signature
  | otherwise = pure
transformFor (TypedSegmentCompile plan operations inner) target env summary
  | ms_mod_name summary == target = \parsed ->
      transformFor inner target env summary parsed >>= mapNativeModule (rewriteParsedSegmentRoot operations plan (ms_hspp_opts summary))
  | otherwise = transformFor inner target env summary
transformFor (ExactScopeCompile purpose _) target env summary = transformFor purpose target env summary
transformFor (GeneratedScaffoldCompile _ purpose) target env summary = transformFor purpose target env summary
transformFor (GeneratedInstanceCheck _ purpose) target env summary = transformFor purpose target env summary

withNativeTypecheckRecovery :: PipelineVariant -> ModuleName -> HscEnv -> ModSummary -> ParsedModule -> IO a -> IO a
withNativeTypecheckRecovery variant target environment summary parsed action
  | ms_mod_name summary /= target || ms_hsc_src summary /= HsSrcFile = action
  | otherwise = case pvGeneratedInstanceCheck variant of
      Nothing -> action
      Just recipe -> withGeneratedInstanceRecovery recipe environment summary parsed action

data ResultBoundary = NativeMergeBoundary | CheckedReceiptBoundary

sessionInterfaceRow :: CapturedSessionInterface -> (ExactIfaceArtifact,CapturedSessionInterface)
sessionInterfaceRow capture =
  let (owner,body) = capturedSessionInterfaceBody capture
  in (ExactIfaceArtifact (unitString (moduleUnit owner)) (moduleNameString (moduleName owner))
      ("<live-session>/" ++ moduleNameString (moduleName owner)) (artifactSha256 body)
      (maybe [] (\(_,_,required) -> required) (capturedSessionInterfaceEvidence capture)),capture)

selectPhaseInterfaceInputs :: HscEnv -> Map.Map ModuleName FinalizedModule -> PhaseHomeAuthority -> [CapturedSessionInterface]
  -> [CapturedSessionInterface] -> Either InterfaceInputFailure
       ([(ExactIfaceArtifact,CapturedSessionInterface)],[(FinalizedModule,HomeModInfo)])
selectPhaseInterfaceInputs environment finalized authority available roots =
  close Set.empty [] [] (map (key . fst . sessionInterfaceRow) roots)
  where
    key artifact = (exactUnit artifact,exactModule artifact)
    sessions = Map.fromListWith (++) [(key artifact,[(artifact,capture)])
      | capture <- roots ++ available,let (artifact,_) = sessionInterfaceRow capture]
    close _ captures products [] = Right (captures,products)
    close seen captures products (owner:pending)
      | owner `Set.member` seen = close seen captures products pending
      | Just selected <- Map.lookup owner sessions =
          close (Set.insert owner seen) (selected ++ captures) products
            (concatMap (exactRequirements . fst) selected ++ pending)
      | Just product' <- Map.lookup (mkModuleName (snd owner)) finalized = do
          home <- case Map.lookup (mkModuleName (snd owner)) (phaModuleHomes authority) of
            Just (PhaseInstalledOrdinaryHome selected) -> Right selected
            Just (PhaseAvailableOrdinaryHome selected) -> Right selected
            Just (PhaseBootHome _) -> Left (InterfacePhaseHomeConflict owner (PhaseHomeBootConflict SelectPhaseDependencies))
            Nothing -> Left (InterfaceInputMissing owner)
          unless (mi_module (hm_iface home) == mkModule (stringToUnit (fst owner)) (mkModuleName (snd owner))
              && sameWorldCellHome (finalizedHomeModInfo product') home)
            (Left (InterfacePhaseHomeConflict owner (PhaseHomeMetadataMismatch SelectPhaseDependencies
              (phaseHomeMetadata (finalizedHomeModInfo product')) (phaseHomeMetadata home))))
          close (Set.insert owner seen) captures ((product',home):products)
            (homeInterfaceUsageOwners environment (hm_iface home) ++ pending)
      | otherwise = Left (InterfaceInputMissing owner)

-- The three production regimes carry actual compiler inputs and captured
-- products. Their closed interpreter owns phase transitions and result views.
data PhaseEnvironmentRegime where
  OrdinaryPhaseEnvironment :: PhaseEnvironmentRegime
  SessionPhaseEnvironment :: SessionPhasePlan -> PhaseEnvironmentRegime
  WorldPhaseEnvironment :: WorldPhasePlan result -> PhaseEnvironmentRegime

data SessionPhasePlan = SessionPhasePlan
  { smpViews :: CycleInterfaceViews
  , smpObservation :: SourceGraphObservation
  , smpGraph :: ModuleGraph
  , smpScope :: SessionScope
  , smpSelectedExact :: Maybe ExactScope
  , smpDeferredMods :: Set.Set NodeKey
  , smpInjected :: IORef (Set.Set ModuleName)
  , smpCaptures :: IORef [CapturedSessionInterface]
  , smpVerifiedClosure :: IORef (Maybe CapturedInterfaceInputs)
  , smpInjectMs :: IORef Integer
  , smpExecution :: PlannedExactExecution
  , smpOriginalHooks :: Hooks
  , smpCheckedAuthority :: IORef CheckedValueImportAuthority
  , smpTiming :: Bool
  }

data WorldPhasePlan result = WorldPhasePlan
  { wmpViews :: CycleInterfaceViews
  , wmpObservation :: SourceGraphObservation
  , wmpOperation :: WorldSourceOperation result
  , wmpImportHydrated :: HydratedExactInterfaces
  , wmpOperandImports :: CheckedValueImportAuthority
  , wmpImportBasis :: WorldImportBasis
  , wmpOperand :: Maybe WorldCellOperandProjection
  , wmpTarget :: ModuleName
  , wmpSourceOwners :: Set.Set (String,String)
  , wmpMatched :: MatchedImportDriver
  , wmpNamespace :: WS.WorldSources
  , wmpInputOwner :: WorldInputReader
  , wmpFacts :: WorldInputFacts
  , wmpAccumulated :: IORef HydratedInterfaceClosure
  , wmpPath :: FilePath
  , wmpOffset :: Int
  , wmpPurpose :: CompilePurpose
  , wmpDeclarationImports :: [(Module,Fingerprint,[DeclarationExport])]
  , wmpParsedDemand :: ParsedModuleDemand
  , wmpAcquired :: IORef (Maybe AcquiredWorldTargetInputs)
  , wmpResolved :: IORef (Maybe WorldCellResolvedInputs)
  , wmpNative :: IORef (Maybe ResolvedNativeSlots)
  , wmpTiming :: Bool
  , wmpPolicy :: RetainedContext
  }

-- Code installation precedes the final after-load selection barrier. It
-- consumes actual retained execution products, rather than env-only authority.
loadPhaseExecution :: PhaseEnvironmentPlan -> PhaseHomeAuthority
  -> (ModSummary -> Ghc (Either HomeModInfo ModSummary)) -> Ghc ()
loadPhaseExecution plan authority ingress = case pepRegime plan of
  SessionPhaseEnvironment session -> loadSessionPhaseExecution session authority ingress
  OrdinaryPhaseEnvironment -> setSession (phaEnvironment authority)
  WorldPhaseEnvironment _ -> setSession (phaEnvironment authority)

afterLoadPhaseEnvironment :: PhaseEnvironmentPlan -> Map.Map (String,String) CanonicalInterfaceAdmission
  -> PhaseHomeAuthority -> Ghc ()
afterLoadPhaseEnvironment plan admitted authority = case pepRegime plan of
  OrdinaryPhaseEnvironment -> setSession (phaEnvironment authority)
  SessionPhaseEnvironment session -> case smpExecution session of
    SourceExactExecution _ -> do
      settled <- liftIO (advancePhaseAuthorityEnvironment authority
        ((phaEnvironment authority) {hsc_mod_graph=smpGraph session}))
      setSession (phaEnvironment settled)
    InstalledExactExecution _ previous -> do
      (settled,_) <- liftIO (restoreLexicalInterfacePhaseForPhase previous authority)
        >>= either (liftIO . fail) pure
      setSession (phaEnvironment settled)
  WorldPhaseEnvironment world -> do
    let observation@(SourceGraphObservation graph _ _) = wmpObservation world
    liftIO (requireSourceObservation observation graph)
    sourceAuthority <- liftIO (advancePhaseAuthorityEnvironment authority
      ((phaEnvironment authority) {hsc_mod_graph=graph}))
    (prefixAuthority,prefixSupport) <- case wmpOperation world of
      WorldCellSource _ _ prefix _ _ _ -> do
        summary <- case [current | ModuleNode _ current <- mgModSummaries' graph
            ,ms_mod_name current == wmpTarget world,ms_hsc_src current == HsSrcFile] of
          [current] -> pure current
          _ -> liftIO (throwIO WorldCellCorrupt)
        (selected,support) <- liftIO (restoreWorldCellPrefixForPhase (wmpViews world) (wmpObservation world) (wmpImportBasis world) summary prefix sourceAuthority)
        pure (selected,[support])
      WorldObservationSource {} -> pure (sourceAuthority,[])
    (importAuthority,importSupport) <- liftIO (restoreWorldImportBasisForPhase (wmpViews world) (wmpObservation world)
      (wmpImportHydrated world) (wmpOperandImports world) (wmpImportBasis world) prefixAuthority)
    (operandAuthority,operandSupport) <- liftIO (restoreWorldCellOperandForPhase
      (wmpViews world) (wmpObservation world) (wmpOperand world) importAuthority)
    setSession (phaEnvironment operandAuthority)
    acquired <- liftIO (readIORef (wmpAcquired world))
    forM_ acquired $ \_ -> do
      (selected,resolved) <- liftIO (resolveWorldModuleInputs world operandAuthority (prefixSupport ++ (importSupport : operandSupport)) admitted)
      settled <- liftIO (advancePhaseAuthorityEnvironment selected (installRetainedUnfoldingsPlugin
        (extendRetainedContext (Map.keysSet (worldResolvedGenerations resolved)) (wmpPolicy world)) (phaEnvironment selected)))
      setSession (phaEnvironment settled)

loadSessionPhaseExecution :: SessionPhasePlan -> PhaseHomeAuthority -> (ModSummary -> Ghc (Either HomeModInfo ModSummary)) -> Ghc ()
loadSessionPhaseExecution session authority freshIngress = do
  setSession (phaEnvironment authority)
  -- Restore the FULL module graph (target included) so the
  -- per-module typecheck can see HPT instances from dep modules:
  -- @hptSomeThingsBelowUs@ walks @moduleGraphModulesBelow
  -- (hsc_mod_graph) target@, and @load'@ left @hsc_mod_graph =
  -- depGraph@ (target absent), which would yield an empty HPT
  -- instance env ("No instance for ToJSON …").
  do hscMG <- getSession
     case plannedExecution of
       SourceExactExecution _ -> do
         settled <- liftIO (advancePhaseAuthorityEnvironment authority (hscMG {hsc_mod_graph=modGraphRaw}))
         setSession (phaEnvironment settled)
       InstalledExactExecution _ previous -> do
         (_,installed) <- liftIO (restoreLexicalInterfacePhaseForPhase previous authority)
           >>= either (liftIO . fail) pure
         setSession (installedLexicalEnvironment installed)
         -- Make clears the HPT. Only after it finishes do retained
         -- canonical artifacts supply compiler bytecode. This never
         -- runs a source frontend or republishes a native product.
         forM_ executionModules $ \selectedModule -> do
           current <- getSession
           let artifact = retainedCompilerArtifact selectedModule
               key = (exactUnit artifact, exactModule artifact)
               summary = retainedCompilerSummary selectedModule
               name = ms_mod_name summary
           home <- maybe (liftIO (throwIO (FinalizedExecutionHomeMissing key))) pure
             (lookupHpt (hsc_HPT current) name)
           liftIO (validateCapturedAdmittedCore (retainedCompilerAdmission selectedModule))
           unless (isJust (homeMod_bytecode (hm_linkable home))) $ do
             attached <- liftIO (admittedCompilerInterface current
               (retainedCompilerAdmission selectedModule) (ms_mod summary))
             compile <- maybe (liftIO (throwIO (FinalizedExecutionCoreMissing key))) pure
               (loadIfaceByteCode current attached (ms_location summary) (md_types (hm_details home)))
             bytecode <- timePhase timing "retained_finalized_bytecode" (liftIO compile)
             setSession (hscUpdateHPT (\table -> addToHpt table name
               home {hm_linkable = justBytecode bytecode}) current)
         -- The actual phase association was restored before code
         -- generation. Keep these newly attached linkables intact.
         baseline <- getSession
         linked <- if null executionModules then pure baseline else do
           unless (isNothing (hscCompileCoreExprHook (hsc_hooks baseline))) $
             liftIO (throwIO (ExecutionSourceUnsupported ("", "retained compiler hook")))
           let shadows = mgModSummaries' (executionLinkGraph executionPlan)
               shadowKeys = Set.fromList (map mkNodeKey shadows)
               link invocation location expression = hscCompileCoreExpr' invocation
                 {hsc_mod_graph=mkModuleGraph
                   (shadows ++ [node | node <- mgModSummaries' (hsc_mod_graph invocation)
                     , mkNodeKey node `Set.notMember` shadowKeys])} location expression
           pure baseline {hsc_hooks=(hsc_hooks baseline) {hscCompileCoreExprHook=Just link}}
         setSession linked
         -- A fresh provider is authored in the current lexical
         -- environment. Compile its whole GHC pipeline after
         -- restoring that environment; hidden execution owners may
         -- supply bytecode, never an orphan instance or family rule.
         forM_ (executionFreshProviders executionPlan) $ \summary -> do
           current <- getSession
           ingress <- freshIngress summary
           hmi <- case ingress of
             Left selected -> pure selected
             Right fresh -> liftIO (compileOne' (Just batchMsg) (exactHomeInstancesFor fresh current)
               fresh 1 1 Nothing emptyHomeModInfoLinkable)
           unless (mi_module (hm_iface hmi) == ms_mod summary
               && (isJust (homeMod_bytecode (hm_linkable hmi)) || isJust (homeMod_object (hm_linkable hmi)))) $
             liftIO (throwIO (ExecutionSourceLinkableMissing
               (unitString (moduleUnit (ms_mod summary)),moduleNameString (ms_mod_name summary))))
           setSession (hscUpdateHPT (\table -> addToHpt table (ms_mod_name summary) hmi) current)
  -- Dependency order matters now that MULTIPLE modules (not just
  -- one leaf target) may need deferred, post-injection compilation:
  -- a deferred module that itself depends on another deferred
  -- module (e.g. the target importing a Val-referencing
  -- @Lib.G<g>@) must see the latter ALREADY reinserted into the HPT
  -- by the time its own turn in the loop comes up.
  -- @mgModSummaries@/@mg_mss@ is not guaranteed topologically
  -- ordered (see its haddock); @topSortModuleGraph@ +
  -- @flattenSCCs@ (both re-exported by the umbrella 'GHC' module
  -- already imported here) give a real deps-before-dependents
  -- order.
  where
    plannedExecution = smpExecution session
    executionPlan = exactExecutionPlan plannedExecution
    executionModules = executionOriginalModules executionPlan
    modGraphRaw = smpGraph session
    timing = smpTiming session

phaseExecutionOwners :: PhaseEnvironmentPlan -> [Module]
phaseExecutionOwners plan = case pepRegime plan of
  SessionPhaseEnvironment session -> map (ms_mod . retainedCompilerSummary)
    (executionOriginalModules (exactExecutionPlan (smpExecution session)))
  OrdinaryPhaseEnvironment -> []
  WorldPhaseEnvironment _ -> []

beforeResultPhaseEnvironment :: PhaseEnvironmentPlan -> ResultBoundary -> Ghc ()
beforeResultPhaseEnvironment plan boundary = case pepRegime plan of
  SessionPhaseEnvironment session -> do
    liftIO (readIORef (smpInjectMs session) >>= emitPhase (smpTiming session) "inject")
    case boundary of
      CheckedReceiptBoundary -> pure ()
      NativeMergeBoundary -> forM_ (smpSelectedExact session) $ \admitted -> do
        environment <- getSession
        verified <- liftIO (validateExactScopeEnvironment environment admitted)
        either (liftIO . fail) pure verified
  OrdinaryPhaseEnvironment -> pure ()
  WorldPhaseEnvironment _ -> pure ()

requireWorldModuleResolved :: WorldPhasePlan result -> IO WorldCellResolvedInputs
requireWorldModuleResolved world = readIORef (wmpResolved world) >>= maybe (throwIO WorldCellCorrupt) pure

phaseInjectedSessionInterfaces :: PhaseEnvironmentPlan -> IO [CapturedSessionInterface]
phaseInjectedSessionInterfaces plan = case pepRegime plan of
  OrdinaryPhaseEnvironment -> pure []
  SessionPhaseEnvironment session -> readIORef (smpCaptures session)
  WorldPhaseEnvironment world -> worldResolvedCaptures <$> requireWorldModuleResolved world

phaseCheckedValueImports :: PhaseEnvironmentPlan -> IO CheckedValueImportAuthority
phaseCheckedValueImports plan = case pepRegime plan of
  OrdinaryPhaseEnvironment -> pure noCheckedValueImports
  SessionPhaseEnvironment session -> do
    verified <- readIORef (smpCheckedAuthority session)
    captures <- readIORef (smpCaptures session)
    injected <- either fail pure (checkedValueImportAuthorityFromCaptures captures)
    pure (unionCheckedValueImports verified injected)
  WorldPhaseEnvironment world -> do
    resolved <- requireWorldModuleResolved world
    let captures = worldResolvedCaptures resolved ++
          [capture | WorldCellOperandProjection _ _ capture _ <- maybe [] pure (wmpOperand world)]
    either fail pure (checkedValueImportAuthorityFromCaptures captures)

finalizeCycleResultEnvironment :: PhaseEnvironmentPlan -> HscEnv -> HscEnv
finalizeCycleResultEnvironment plan environment = case pepRegime plan of
  SessionPhaseEnvironment session -> hscUpdateFlags canonicalizeDFlags environment {hsc_hooks=smpOriginalHooks session}
  OrdinaryPhaseEnvironment -> environment
  WorldPhaseEnvironment _ -> environment

beforeModulePhaseEnvironment :: PhaseEnvironmentRegime -> Map.Map ModuleName FinalizedModule
  -> Map.Map (String,String) CanonicalInterfaceAdmission -> PhaseHomeAuthority -> ModSummary -> Ghc ()
beforeModulePhaseEnvironment OrdinaryPhaseEnvironment _ _ _ _ = pure ()
beforeModulePhaseEnvironment (SessionPhaseEnvironment plan) products _ authority summary =
  beforeSessionModulePhase plan products authority summary
beforeModulePhaseEnvironment (WorldPhaseEnvironment plan) _ admitted authority summary =
  beforeWorldModulePhase plan admitted authority summary

beforeSessionModulePhase :: SessionPhasePlan -> Map.Map ModuleName FinalizedModule
  -> PhaseHomeAuthority -> ModSummary -> Ghc ()
beforeSessionModulePhase plan finalizedProducts authority modSum =
  when (mkNodeKey (ModuleNode [] modSum) `Set.member` deferredMods) $ do
    injected <- liftIO (readIORef injectedRef)
    let directImports = sourceImportOwners modSum
        needed =
          [ valueModule
          | valueModule <- ssValIfaces scope
          , let moduleName = renderSessionModule valueModule
          , mkModule (homeUnitAsUnit (hsc_home_unit current)) moduleName `Set.member` directImports
          , moduleName `Set.notMember` injected
          ]
    unless (null needed) $ do
      -- Inject only the value modules this source module imports.
      -- Declaration and value generations form one chronological
      -- dependency DAG: an older Lib may need an older Val, while
      -- a newer Val's type may mention that Lib. Eagerly injecting
      -- every live Val before the first deferred Lib creates a
      -- false cycle and makes GHC reject the still-unloaded Lib.
      (hscInjected, injectMs) <- timeSection $ do
        hsc0 <- getSession
        case selectedExact of
          Just admitted | scopePurpose admitted /= NoCheckedPurpose -> do
            let wanted = map (moduleNameString . renderSessionModule) needed
                artifacts = [value | value <- scopeValueInterfaces admitted, exactModule value `elem` wanted]
            when (length artifacts /= length needed) $ liftIO $ ioError $ userError
              "checked value injection lacks exact captured input bytes"
            closure' <- liftIO (readIORef verifiedClosureRef) >>= maybe
              (liftIO $ ioError $ userError "checked value injection lacks its verified closure") pure
            selected <- either (liftIO . throwIO) pure (selectCapturedInterfaceInputs closure' artifacts)
            hydrated <- liftIO (hydrateInterfaceInputsForPhase authority selected)
            installed <- liftIO (installLexicalInterfaces interfaceViews hydrated
              (CheckedValueLexicalInputs observation modGraphRaw artifacts))
              >>= either (liftIO . fail) pure
            selectedAuthority <- liftIO (advancePhaseHomeAuthority authority hydrated)
            settled <- liftIO (advancePhaseAuthorityEnvironment selectedAuthority (installedLexicalEnvironment installed))
            pure (phaEnvironment settled)
          _ -> do
                (hydrated, captured) <- injectSessionScopeWithCaptures
                  (scope { ssValIfaces = needed }) hsc0
                injectedAuthority <- liftIO (admitInjectedSessionPhase authority hydrated captured)
                prior <- liftIO (readIORef injectedInterfacesRef)
                (rows,products) <- either (liftIO . throwIO) pure
                  (selectPhaseInterfaceInputs hydrated finalizedProducts injectedAuthority prior captured)
                let emptyInputs = emptyHydratedInterfaceClosure
                actualProducts <- liftIO $ forM products $ \(product',home) ->
                  retainCompletedModuleInterface hydrated product' home
                inputs <- liftIO (captureCompletedInterfaceInputs hydrated emptyInputs rows actualProducts)
                owner <- liftIO (installCompletedInterfaceInputsForPhase injectedAuthority inputs)
                selectedAuthority <- liftIO (advancePhaseHomeAuthority injectedAuthority owner)
                installed <- liftIO (installLexicalInterfaces interfaceViews owner
                  (CheckedValueLexicalInputs observation modGraphRaw (map (fst . sessionInterfaceRow) captured)))
                  >>= either (liftIO . fail) pure
                settled <- liftIO (advancePhaseAuthorityEnvironment selectedAuthority (installedLexicalEnvironment installed))
                liftIO (modifyIORef' injectedInterfacesRef (captured ++))
                pure (phaEnvironment settled)
      setSession hscInjected
      liftIO $ do
        modifyIORef' injectedRef
          (`Set.union` Set.fromList (map renderSessionModule needed))
        modifyIORef' injectMsRef (+ injectMs)
  where
    interfaceViews = smpViews plan
    observation = smpObservation plan
    modGraphRaw = smpGraph plan
    scope = smpScope plan
    selectedExact = smpSelectedExact plan
    deferredMods = smpDeferredMods plan
    injectedRef = smpInjected plan
    injectedInterfacesRef = smpCaptures plan
    verifiedClosureRef = smpVerifiedClosure plan
    injectMsRef = smpInjectMs plan
    current = phaEnvironment authority

beforeWorldModulePhase :: WorldPhasePlan result -> Map.Map (String,String) CanonicalInterfaceAdmission
  -> PhaseHomeAuthority -> ModSummary -> Ghc ()
beforeWorldModulePhase plan admitted authority summary = do
  (prefixAuthority,prefixSupport) <- case wmpOperation plan of
    WorldCellSource _ _ prefix _ _ _ -> do
      (selected,support) <- liftIO
        (restoreWorldCellPrefixForPhase (wmpViews plan) (wmpObservation plan) (wmpImportBasis plan) summary prefix authority)
      pure (selected,[support])
    WorldObservationSource {} -> pure (authority,[])
  (importAuthority,importSupport) <- liftIO (restoreWorldImportBasisForPhase (wmpViews plan) (wmpObservation plan)
    (wmpImportHydrated plan) (wmpOperandImports plan) (wmpImportBasis plan) prefixAuthority)
  (operandAuthority,operandSupport) <- liftIO (restoreWorldCellOperandForPhase
    (wmpViews plan) (wmpObservation plan) (wmpOperand plan) importAuthority)
  setSession (phaEnvironment operandAuthority)
  when (ms_mod_name summary == wmpTarget plan) $ do
    (selected,resolved) <- liftIO (resolveWorldModuleInputs plan operandAuthority (prefixSupport ++ (importSupport : operandSupport)) admitted)
    settled <- liftIO (advancePhaseAuthorityEnvironment selected (installRetainedUnfoldingsPlugin
      (extendRetainedContext (Map.keysSet (worldResolvedGenerations resolved)) (wmpPolicy plan)) (phaEnvironment selected)))
    setSession (phaEnvironment settled)

translateHeldWorldInputFailure :: FilePath -> WorldInputsFailure -> IO result
translateHeldWorldInputFailure path (WorldInputsFailure cause detail) = do
  emitWorldAcquisitionRejection "world carried import" path detail
  logger <- readLogger "tidepool.compiler.world"
  logTrace logger "world.cell.stage"
    [("stage",LogText "import-refused"),("target",LogText path),("detail",LogText detail)]
  throwIO (case cause of WorldInputsUnavailable -> WorldCellUnavailable; WorldInputsCorrupt -> WorldCellCorrupt)

resolveWorldModuleInputs :: WorldPhasePlan result -> PhaseHomeAuthority -> [HydratedExactInterfaces]
  -> Map.Map (String,String) CanonicalInterfaceAdmission -> IO (PhaseHomeAuthority,WorldCellResolvedInputs)
resolveWorldModuleInputs plan authority support admitted = do
  let environment = phaEnvironment authority
      inputAnnotation = case operation of
        WorldCellSource {} -> Nothing
        WorldObservationSource _ (WorldObservationStage scaffold _ _ _ _ _ _ _ _) ->
          (\signature -> (1,signature)) <$> worldObservationInputType scaffold
      requestTypes = worldLexicalObservation (worldInputsLexicalSurface facts) >>= worldObservationRequestTypes
  annotations <- resolveNativeAnnotations environment requestTypes inputAnnotation
  writeIORef nativeRef (Just annotations)
  existing <- readIORef acquiredRef
  (selectedAuthority,acquired) <- case existing of
    Just previous -> do
      emitCount timing "world.cell.demand_rebindings" 1
      selected <- installCompletedInterfaceInputsForPhase authority
        (hydratedExactInputs (awtiHydratedInterfaces previous))
      advanced <- advancePhaseHomeAuthority authority selected
      pure (advanced,previous {awtiHydratedInterfaces=selected})
    Nothing -> do
      baseScope <- case operation of
        WorldCellSource _ _ (WorldCellPrefix _ _ _ _ _ scope _ _) _ _ _ -> pure scope
        WorldObservationSource _ (WorldObservationStage _ _ _ _ _ _ _ _ scope) -> pure scope
      demandScope <- case operandProjection of
        Just projection@(WorldCellOperandProjection value _ _ name) -> either (const (throwIO WorldCellCorrupt)) pure $
          associateSegmentDemandName name (operandAlias value) (WorldOperandBinding projection) baseScope
        Nothing -> pure baseScope
      emitCount timing "world.cell.demand_resolutions" 1
      let available = environment
      annotatedDemand <- annotateModuleDemand annotations parsedDemand
      refinedDemand <- case matched of
        MatchedImportDriver (ScopedImportAdmission (GeneratedImportCapture whole) _ _) driver _ _ -> do
          declared <- refineDeclarationImports available
            (unannotatedModule (beginImportRefinement driver))
          projectRefinedDemandImports whole driver (nativeImportSyntax declared) annotatedDemand
        _ -> throwIO WorldCellCorrupt
      (quoteAdmissions,quoteCaptures) <- quoteInputs admitted
      (selectedAuthority,acquired) <- acquireWorldCellInputs (wmpNamespace plan) (wmpInputOwner plan) facts accumulated path
        offset sourceOwners authority quoteAdmissions quoteCaptures demandScope refinedDemand (case operation of
          WorldCellSource {} -> WorldCellInputDemand
          WorldObservationSource {} -> WorldObservationInputDemand)
      pure (selectedAuthority,acquired)
  let selected = awtiHydratedInterfaces acquired
      artifacts = nub [worldDemandArtifact binding | (_,binding) <- awtiBindings acquired]
  installed <- installLexicalInterfaces (wmpViews plan) selected
    (CheckedValueLexicalInputs (wmpObservation plan) (hsc_mod_graph (phaEnvironment selectedAuthority)) artifacts)
    >>= either (throwIO . InterfaceCapturedSelectionFailure) pure
  settled <- advancePhaseAuthorityEnvironment selectedAuthority (installedLexicalEnvironment installed)
  (bound,phase) <- bindAndMergeHydratedInterfacePhases (phaEnvironment settled) selected support
  resolved <- resolveWorldTargetAliases acquired bound phase
  writeIORef acquiredRef (Just (worldResolvedAcquired resolved))
  writeIORef resolvedRef (Just resolved)
  pure (settled,resolved)

  where
    operation = wmpOperation plan
    resolvedRef = wmpResolved plan
    acquiredRef = wmpAcquired plan
    nativeRef = wmpNative plan
    operandProjection = wmpOperand plan
    timing = wmpTiming plan
    facts = wmpFacts plan
    parsedDemand = wmpParsedDemand plan
    accumulated = wmpAccumulated plan
    path = wmpPath plan
    offset = wmpOffset plan
    sourceOwners = wmpSourceOwners plan
    matched = wmpMatched plan
    quoteInputs = worldModuleQuoteInputs operation parsedDemand (wmpImportBasis plan) accumulated
    refineDeclarationImports env parsed = do
      local <- case originalPurpose (wmpPurpose plan) of
        OriginalDeclarationCompile -> refineOriginalDeclaration (wmpPurpose plan) env parsed
        _ -> pure parsed
      refineProgramDeclarationImports (wmpDeclarationImports plan) env local

worldModuleQuoteInputs :: WorldSourceOperation result -> ParsedModuleDemand -> WorldImportBasis -> IORef HydratedInterfaceClosure
  -> Map.Map (String,String) CanonicalInterfaceAdmission
  -> IO (Map.Map (String,String) CanonicalInterfaceAdmission,CapturedInterfaceInputs)
worldModuleQuoteInputs operation parsedDemand importBasis accumulated admitted
  | not (moduleDemandHasBashQuotes parsedDemand) = do
      empty <- either throwIO pure (capturedInterfaceInputs [])
      pure (Map.empty,empty)
  | otherwise = do
      selected <- foldM (\known entry -> do
        origin <- either fail pure (worldTypeCanonicalInterfaceAdmission entry)
        case origin of
          Nothing -> pure known
          Just proof -> do
            let artifact = worldTypeEntryArtifact entry
                key = (exactUnit artifact,exactModule artifact)
                same (ModuleInterfaceAdmission left) (ModuleInterfaceAdmission right) =
                  normalizeInterfaceEvidence (ModuleInterfaceEvidence left)
                    == normalizeInterfaceEvidence (ModuleInterfaceEvidence right)
                same left right = left == right
            forM_ (Map.lookup key known) $ \previous -> unless (same previous proof)
              (throwIO WorldCellCorrupt)
            pure (Map.insert key proof known)) admitted (worldImportEntries importBasis)
      captured <- readIORef accumulated >>= either throwIO pure . hydratedClosureAsCapturedInputs
      let prefix = case operation of
            WorldCellSource _ _ (WorldCellPrefix _ (CompletedPrefixHomes _ sources _) _ _ _ _ _ _) _ _ _ -> sources
            _ -> Map.empty
      pure (Map.union selected prefix,captured)

data LoadHomeRestorePhase
  = MakeModuleFrontend !ModSummary
  | CheckedModuleFrontend !ModSummary
  | AfterLoadBarrier

data OrdinaryHomeAdmission = CurrentSourceAdmission | CompletedPrefixAdmission

-- One closed plan retains the actual phase regime and ordered result inputs.
data PhaseEnvironmentPlan = PhaseEnvironmentPlan
  { pepLoadGraph :: ModuleGraph
  , pepSummaries :: [ModSummary]
  , pepKeepPrivateResult :: Bool
  , pepResultBinders :: [String]
  , pepRegime :: PhaseEnvironmentRegime
  }

-- | A deferred source's transient parse/typecheck/desugar handoff. It is
-- consumed immediately by finalization, never stored in a reusable product.
data ModuleFront = ModuleFront
  { mfSummary    :: ModSummary
  , mfHscEnv     :: HscEnv
  , mfTcGblEnv   :: TcGblEnv
  , mfPackageImports :: PackageImportEvidence
  , mfDesugared  :: ModGuts
  , mfReferencedModules :: Set.Set Module
  , mfQuasiQuoteUse :: !QuasiQuoteUse
    -- ^ Classified once from the parsed source in 'compileFront'; see
    -- 'classifyQuasiQuoteUse'.
  , mfHasDependentFiles :: Bool
    -- ^ Request-time inputs recorded by this module's typecheck.
  }

-- A request-local finalized frontend has no mutable compiler environment.
-- Site preparation reads instances from its canonical ModDetails.
data LoadedModule = LoadedModule
  { loadedSummary :: ModSummary
  , loadedFacts :: !ModuleFacts
  , loadedOutput :: ModuleOutput
  , loadedAcquisition :: AcquiredOriginalProduct
  }

loadedFinalized :: LoadedModule -> FinalizedModule
loadedFinalized = acquiredOriginalFinalization . loadedAcquisition

freshLoadedModule :: ModSummary -> ModuleFacts -> ModuleOutput -> FinalizedModule -> LoadedModule
freshLoadedModule summary facts output original = LoadedModule summary facts output
  (FreshCompletion (FreshSourceAdmission (ms_mod summary) (ms_hsc_src summary)
    (ms_hs_hash summary) (ml_hs_file (ms_location summary))) original)

data CanonicalFrontendFailure
  = CustomLoadPhaseHook
  | CustomLoadFrontendHook
  | UnsupportedLoadBackend
  | CompilerProducerUnavailable
  | CompilerProducerScopeMismatch
  | LoadedFinalizationOwnerMismatch
  | MissingLoadedFrontend
  | MissingLoadedFinalization
  | DuplicateLoadedFinalization Module
  | UnfinishedLoadedFrontend
  | CandidateInterfaceBytesMismatch ModuleName
  | CandidateOriginalHomeMissing ModuleName
  | OriginalNativeHomeMissing Module
  | OriginalNativeInterfaceMismatch Module
  | OriginalNativeInputOwnerConflict Module
  | OriginalNativeNameConflict Name
  | CandidateFrontendReplayRefused ModuleName
  | MissingFinalizedFacts ModuleName

instance Show CanonicalFrontendFailure where
  showsPrec precedence failure = case failure of
    CustomLoadPhaseHook -> showString "CustomLoadPhaseHook"
    CustomLoadFrontendHook -> showString "CustomLoadFrontendHook"
    UnsupportedLoadBackend -> showString "UnsupportedLoadBackend"
    CompilerProducerUnavailable -> showString "CompilerProducerUnavailable"
    CompilerProducerScopeMismatch -> showString "CompilerProducerScopeMismatch"
    LoadedFinalizationOwnerMismatch -> showString "LoadedFinalizationOwnerMismatch"
    MissingLoadedFrontend -> showString "MissingLoadedFrontend"
    MissingLoadedFinalization -> showString "MissingLoadedFinalization"
    DuplicateLoadedFinalization owner -> renderGhc "DuplicateLoadedFinalization" owner
    UnfinishedLoadedFrontend -> showString "UnfinishedLoadedFrontend"
    CandidateInterfaceBytesMismatch owner -> argument "CandidateInterfaceBytesMismatch" (showsPrec 11 owner)
    CandidateOriginalHomeMissing owner -> argument "CandidateOriginalHomeMissing" (showsPrec 11 owner)
    OriginalNativeHomeMissing owner -> renderGhc "OriginalNativeHomeMissing" owner
    OriginalNativeInterfaceMismatch owner -> renderGhc "OriginalNativeInterfaceMismatch" owner
    OriginalNativeInputOwnerConflict owner -> renderGhc "OriginalNativeInputOwnerConflict" owner
    OriginalNativeNameConflict name -> renderGhc "OriginalNativeNameConflict" name
    CandidateFrontendReplayRefused owner -> argument "CandidateFrontendReplayRefused" (showsPrec 11 owner)
    MissingFinalizedFacts owner -> argument "MissingFinalizedFacts" (showsPrec 11 owner)
    where
      argument label value = showParen (precedence > 10)
        (showString label . showChar ' ' . value)
      renderGhc :: Outputable a => String -> a -> ShowS
      renderGhc label value = argument label (showString (showSDocUnsafe (ppr value)))

instance Exception CanonicalFrontendFailure

data CanonicalLoadFailure
  = CanonicalLoadCancellation SomeException
  | CanonicalLoadPreparationFailure SomeException
  | CanonicalLoadTypedFailure TypedSegmentFailure
  | CanonicalLoadFrontendFailure CanonicalFrontendFailure
  | CanonicalLoadNativeFailure NativePreparationFailure
  | CanonicalLoadWorldInputsFailure WorldInputsFailure
  | CanonicalLoadWorldRefusal WorldCellRefusal
  | CanonicalLoadInterfaceFailure InterfaceInputFailure
  | CanonicalLoadInstanceFailure GeneratedInstanceRejection
  | CanonicalLoadSourceFailure SourceError
  | CanonicalLoadUnclassified SomeException

data CanonicalLoadOrigin
  = TypedTargetPreparation ModuleName
  | LoadFrontend ModuleName
  | LoadFinalization ModuleName
  | LoadBackend ModuleName
  | OtherLoadPhase
  deriving (Show)

data RetainedLoadFailure = RetainedLoadFailure CanonicalLoadOrigin CanonicalLoadFailure

newtype LoadFailureOwner = LoadFailureOwner (IORef (Maybe RetainedLoadFailure))

-- GHC Make can turn a hook exception into a Failed flag. Selection belongs to
-- this request owner, not the order in which its caller reads several refs.
-- Specific compiler refusals outrank a consequential frontend/source error;
-- cancellation and the preparation callback retain their original exceptions.
data LoadFailurePriority
  = UnclassifiedPriority
  | SourcePriority
  | InstancePriority
  | FrontendPriority
  | SpecificPriority
  | TypedPriority
  | PreparationPriority
  | CancellationPriority
  deriving (Eq, Ord)

loadFailurePriority :: CanonicalLoadFailure -> LoadFailurePriority
loadFailurePriority failure = case failure of
  CanonicalLoadCancellation _ -> CancellationPriority
  CanonicalLoadPreparationFailure _ -> PreparationPriority
  CanonicalLoadTypedFailure _ -> TypedPriority
  CanonicalLoadFrontendFailure _ -> FrontendPriority
  CanonicalLoadNativeFailure _ -> SpecificPriority
  CanonicalLoadWorldInputsFailure _ -> SpecificPriority
  CanonicalLoadWorldRefusal _ -> SpecificPriority
  CanonicalLoadInterfaceFailure _ -> SpecificPriority
  CanonicalLoadInstanceFailure _ -> InstancePriority
  CanonicalLoadSourceFailure _ -> SourcePriority
  CanonicalLoadUnclassified _ -> UnclassifiedPriority

recordLoadFailure :: LoadFailureOwner -> CanonicalLoadOrigin -> CanonicalLoadFailure -> IO ()
recordLoadFailure (LoadFailureOwner owner) origin incoming = atomicModifyIORef' owner $ \previous ->
  let retained = case previous of
        Just (RetainedLoadFailure _ known)
          | loadFailurePriority known >= loadFailurePriority incoming -> previous
        _ -> Just (RetainedLoadFailure origin incoming)
  in (retained, ())

classifyLoadFailure :: Bool -> SomeException -> Maybe CanonicalLoadFailure
classifyLoadFailure target failure
  | Just (_ :: SomeAsyncException) <- fromException failure = Just (CanonicalLoadCancellation failure)
  | target, Just cause <- fromException failure = Just (CanonicalLoadTypedFailure cause)
  | Just cause <- fromException failure = Just (CanonicalLoadFrontendFailure cause)
  | Just cause <- fromException failure = Just (CanonicalLoadNativeFailure cause)
  | Just cause <- fromException failure = Just (CanonicalLoadWorldInputsFailure cause)
  | Just cause <- fromException failure = Just (CanonicalLoadWorldRefusal cause)
  | Just cause <- fromException failure = Just (CanonicalLoadInterfaceFailure cause)
  | target, Just cause <- fromException failure = Just (CanonicalLoadInstanceFailure cause)
  | Just cause <- fromException failure =
      if target then Just (CanonicalLoadSourceFailure cause) else Nothing
  | otherwise = Just (CanonicalLoadUnclassified failure)

observeLoadFailure :: LoadFailureOwner -> CanonicalLoadOrigin -> Bool -> IO a -> IO a
observeLoadFailure owner origin target action = action `catch` \(failure :: SomeException) -> do
  forM_ (classifyLoadFailure target failure) (recordLoadFailure owner origin)
  throwIO failure

throwCanonicalLoadFailure :: CanonicalLoadFailure -> IO a
throwCanonicalLoadFailure (CanonicalLoadCancellation failure) = throwIO failure
throwCanonicalLoadFailure (CanonicalLoadPreparationFailure failure) = throwIO failure
throwCanonicalLoadFailure (CanonicalLoadTypedFailure failure) = throwIO failure
throwCanonicalLoadFailure (CanonicalLoadFrontendFailure failure) = throwIO failure
throwCanonicalLoadFailure (CanonicalLoadNativeFailure failure) = throwIO failure
throwCanonicalLoadFailure (CanonicalLoadWorldInputsFailure failure) = throwIO failure
throwCanonicalLoadFailure (CanonicalLoadWorldRefusal failure) = throwIO failure
throwCanonicalLoadFailure (CanonicalLoadInterfaceFailure failure) = throwIO failure
throwCanonicalLoadFailure (CanonicalLoadInstanceFailure failure) = throwIO failure
throwCanonicalLoadFailure (CanonicalLoadSourceFailure failure) = throwIO failure
throwCanonicalLoadFailure (CanonicalLoadUnclassified failure) = throwIO failure

rethrowLoadFailure :: Bool -> LoadFailureOwner -> IO ()
rethrowLoadFailure timing (LoadFailureOwner owner) = readIORef owner >>= mapM_ (\(RetainedLoadFailure origin failure) -> do
  -- Optional diagnostics cannot replace the primary refusal. An already
  -- retained cancellation does no more diagnostic IO; a new cancellation
  -- during reporting still propagates rather than becoming a source failure.
  when (timing && loadFailurePriority failure /= CancellationPriority) $ do
    reported <- try (compilerDiagnostic ("tidepool-load-failure-origin=" ++ show origin))
    case reported of
      Left secondary | Just (_ :: SomeAsyncException) <- fromException secondary -> throwIO secondary
      _ -> pure ()
  throwCanonicalLoadFailure failure)

-- Imported Originals are global Ids, which exprFreeVars deliberately omits.
freeIdsOfBinds :: [CoreBind] -> [Id]
freeIdsOfBinds bindings = nonDetEltsUniqSet (unionManyUniqSets
  [exprSomeFreeVars isId value | binding <- bindings, value <- rhs binding])
  where
    rhs (NonRec _ value) = [value]
    rhs (Rec pairs) = map snd pairs

-- The interpreter backend completes the same partial interface and tidy Core.
-- This handoff exists only between PostTc and Backend in one load operation.
data PendingFinalization = PendingFinalization
  { pendingSummary :: ModSummary
  , pendingFacts :: !ModuleFacts
  , pendingOutput :: ModuleOutput
  , pendingTidyGuts :: CgGuts
  , pendingDetails :: ModDetails
  , pendingEnvironment :: HscEnv
  }

-- Exact artifact operations have no authored source target. They use the
-- extractor's same target/package flags, then create their own fresh lexical
-- scope before loading any interface.
withExactInterfaceTransaction :: [FilePath] -> (ExactInterfaceOperations -> IO a) -> IO a
withExactInterfaceTransaction includes use =
  withResidentCompilerScopes includes $ \runScope ->
    runScope (pure ()) $ \compiler ->
      withScopedExactInterfaceTransaction compiler includes use

-- Supported finite callers use the resident kernel for one scope. The
-- returned compiler facts do not extend that scope or its interpreter lease.
runPipelineSessionSelected
  :: PipelineSelection result -> Set.Set SymbolIdentity -> CompilePurpose -> Maybe SessionScope
  -> FilePath -> [FilePath] -> Maybe FilePath -> IO result
runPipelineSessionSelected selection retained purpose session path includes products =
  withResidentCompilerScopes includes $ \runScope ->
    runScope (pure ()) $ \scope ->
      scopedCompile scope selection retained purpose session path includes products

-- ---------------------------------------------------------------------------
-- Resident compilation state
-- ---------------------------------------------------------------------------

-- | One dependency product in its owning compiler transaction. Reuse checks
-- the complete module owner as well as its source and dependency witnesses.
data MemoValidity = MemoValidity
  { memoSourceHash :: Fingerprint
  , memoUnfoldingPolicy :: ModuleUnfoldingPolicy
    -- A source hash does not change when one of its imports switches between
    -- a home module and a package module. Preserve the home-resolution shape
    -- that produced the body so removing a shadow cannot reuse stale Core.
  , memoHomeDependencies :: Map.Map HomeDependency HomeDependencyDigest
    -- | The session incarnation this entry was produced under (the Rust
    -- @SessionId@, decimal text), for a @Tidepool.Session.*@ module only --
    -- 'Nothing' for every ordinary library entry. A @Tidepool.Session.Val@/
    -- @Lib@ module name is per-incarnation-local (its generation counter
    -- resets to 0 on a fresh incarnation at the same session root, or names
    -- a wholly different session on the same warm daemon), so identical
    -- source bytes do not imply identical content: two incarnations' same-
    -- named hand-written carrier stub can be byte-for-byte equal while a
    -- real bind's same-named module differs in what it imports or the
    -- '.hi' it was compiled from. 'lookupValidMemo' requires this field to
    -- match the CURRENT request's incarnation, in addition to the source
    -- hash and home-dependency checks above, before reusing a session
    -- module's entry within its owning transaction.
  , memoIncarnation :: Maybe String
    -- Both positive and negative instance/family/orphan availability depend on
    -- the module's fixed imported lexical closure, including unused imports.
    -- GHC's actual interface usages additionally seal indirect type dependencies.
  , memoExactImportEnvironment :: Map.Map (String,String) HomeDependencyDigest
  , memoExactUsages :: Map.Map (String,String) HomeDependencyDigest
  } deriving (Eq, Ord)

-- The immutable ingress narrows version lookup before checking the saved
-- GHC usage set. Unrelated historical versions never participate in selection.
data MemoSelectionKey = MemoSelectionKey Fingerprint ModuleUnfoldingPolicy
  (Map.Map HomeDependency HomeDependencyDigest) (Maybe String)
  (Map.Map (String,String) HomeDependencyDigest)
  deriving (Eq, Ord)

data MemoSelectionRefusal
  = MemoSelectionOwner | MemoSelectionUnsealedClosure | MemoSelectionUnsealedUsage
  | MemoSelectionSourceHash | MemoSelectionUnfoldingPolicy | MemoSelectionHomeDependencies
  | MemoSelectionExactEnvironmentAndUsages | MemoSelectionIncarnation
  deriving (Eq, Show)

memoSelectionRefusalName :: MemoSelectionRefusal -> String
memoSelectionRefusalName reason = case reason of
  MemoSelectionOwner -> "owner"
  MemoSelectionUnsealedClosure -> "unsealed_closure"
  MemoSelectionUnsealedUsage -> "unsealed_usage"
  MemoSelectionSourceHash -> "source_hash"
  MemoSelectionUnfoldingPolicy -> "unfolding_policy"
  MemoSelectionHomeDependencies -> "home_dependencies"
  MemoSelectionExactEnvironmentAndUsages -> "exact_environment_and_usages"
  MemoSelectionIncarnation -> "incarnation"

memoSelectionKey :: MemoValidity -> MemoSelectionKey
memoSelectionKey validity = MemoSelectionKey (memoSourceHash validity)
  (memoUnfoldingPolicy validity) (memoHomeDependencies validity) (memoIncarnation validity)
  (memoExactImportEnvironment validity)

data HomeSourceKind = OrdinaryHomeSource | BootHomeSource
  deriving (Eq, Ord, Show)

data HomeDependency = HomeDependency ModuleName HomeSourceKind
  deriving (Eq, Ord)

data HomeDependencyWitness = HomeDependencyWitness (Maybe FilePath) Fingerprint
  deriving (Eq, Show)

newtype HomeDependencyDigest = HomeDependencyDigest BS.ByteString
  deriving (Eq, Ord)

-- Hash each SCC in the typed home graph once. Entries retain only the digest
-- for each direct import, so chains use linear table work and linear aggregate
-- memo storage instead of copying a transitive witness map into every module.
homeDependencyDigests
  :: Map.Map HomeDependency (HomeDependencyWitness, [HomeDependency])
  -> Map.Map HomeDependency BS.ByteString
  -> (Map.Map HomeDependency HomeDependencyDigest, Int)
homeDependencyDigests graph policies = dependencyIdentityDigests ownFrame (Map.map snd graph)
  where
    -- Paths are freshly observed, but equal source bytes in another checkout
    -- retain the same compiled identity. Owner/kind and content remain sealed.
    ownFrame dependency = BS8.pack
      (moduleNameString name ++ "\0" ++ show kind ++ "\0" ++ show fingerprint ++ "\0")
        <> Map.findWithDefault BS.empty dependency policies
      where
        HomeDependency name kind = dependency
        HomeDependencyWitness _selectedPath fingerprint = fst (graph Map.! dependency)

dependencyClosure :: Ord owner => Map.Map owner (Set.Set owner) -> Set.Set owner -> Set.Set owner
dependencyClosure graph changed = visit Set.empty (Set.toList changed)
  where
    visit seen [] = seen
    visit seen (owner:rest)
      | owner `Set.member` seen = visit seen rest
      | otherwise = visit (Set.insert owner seen)
          (Set.toList (Map.findWithDefault Set.empty owner graph) ++ rest)

reverseDependencyClosure :: Ord owner => Map.Map owner (Set.Set owner) -> Set.Set owner -> Set.Set owner
reverseDependencyClosure graph changed = dependencyClosure dependents changed
  where
    dependents = Map.fromListWith Set.union
      [(dependency,Set.singleton owner) | (owner,dependencies) <- Map.toList graph
        , dependency <- Set.toList dependencies]

sourceImportOwners :: ModSummary -> Set.Set Module
sourceImportOwners summary = Set.fromList (mapMaybe selected
  (ms_textual_imps summary ++ ms_srcimps summary))
  where
    selected (qualifier,locatedName) = case qualifier of
      NoPkgQual -> Just (mkModule (moduleUnit (ms_mod summary)) (unLoc locatedName))
      ThisPkg unit -> Just (mkModule (stringToUnit (unitIdString unit)) (unLoc locatedName))
      OtherPkg _ -> Nothing

-- Load deferral follows GHC's resolved graph. Excluded source-less home
-- imports have no downsweep edge, so retain their qualifier and boot kind.
-- A source/boot pair belongs to one SOURCE component and is deferred together.
sourceLoadDependencyGraph :: ModuleGraph -> Map.Map NodeKey (Set.Set NodeKey)
sourceLoadDependencyGraph graph = Map.fromListWith Set.union
  ([(mkNodeKey node, Set.fromList (nodeDependencies False node)) | node <- nodes]
    ++ [(mkNodeKey node, Set.fromList (excludedImports summary))
      | node@(ModuleNode _ summary) <- nodes]
    ++ [(key, Set.singleton sibling) | node@(ModuleNode _ summary) <- nodes
      , let key = mkNodeKey node
            sibling = mkNodeKey (ModuleNode [] summary
              {ms_hsc_src=if ms_hsc_src summary == HsBootFile then HsSrcFile else HsBootFile})
      , sibling `Set.member` keys])
  where
    nodes = mgModSummaries' graph
    keys = Set.fromList (map mkNodeKey nodes)
    excludedImports = sourceImportNodeKeys

-- Actual import edges keep SOURCE and ordinary keys distinct. The separate
-- load-deferral graph also pairs boot siblings, but those are not GHC edges.
sourceImportNodeKeys :: ModSummary -> [NodeKey]
sourceImportNodeKeys summary =
  [mkNodeKey (ModuleNode [] summary {ms_mod=owner, ms_hsc_src=sourceKind})
  | (sourceKind, imports) <- [(HsSrcFile,ms_textual_imps summary),(HsBootFile,ms_srcimps summary)]
  , (qualifier,name) <- imports
  , Just owner <- [case qualifier of
      NoPkgQual -> Just (mkModule (moduleUnit (ms_mod summary)) (unLoc name))
      ThisPkg unit -> Just (mkModule (stringToUnit (unitIdString unit)) (unLoc name))
      OtherPkg _ -> Nothing]]

sourceDependencyGraph :: ModuleGraph -> Map.Map Module (Set.Set Module)
sourceDependencyGraph graph = Map.fromListWith Set.union
  [(ms_mod summary,sourceImportOwners summary) | ModuleNode _ summary <- mgModSummaries' graph]

-- Exact and World originals retain their authenticated inputs. Transient value
-- injection refuses its importing closure, including recorded indirect home uses.
unsealedSourceInputs :: PipelineVariant -> HscEnv -> Set.Set Module
unsealedSourceInputs variant env = Set.fromList
  [mkModule home name | name <- pvDownsweepExcludes variant
    , mkModule home name `Set.notMember` sealed]
  where
    home = homeUnitAsUnit (hsc_home_unit env)
    sealed = Set.fromList (exact ++ world)
    exact = [mkModule (stringToUnit (exactUnit artifact)) (mkModuleName (exactModule artifact))
        | scope <- maybe [] pure (pvExactScope variant)
        , artifact <- map (\(value,_,_) -> value) (scopeInterfaces scope)
          ++ [value | scopePurpose scope /= NoCheckedPurpose, value <- scopeValueInterfaces scope]]
    world = concat
      -- The import basis authenticates the complete TYPE closure, including
      -- dependency-only checked values. The active operand has a separate
      -- owner and is deliberately not added from its downsweep exclusion.
      [ [mi_module (worldTypeEntryInterface entry) | entry <- worldImportEntries imports]
        ++ [mkModule (stringToUnit unit) name | (name,unit) <- Map.toAscList prefix]
      | WorldSourceInputBasis {wsibImports=imports,wsibPrefix=WorldPrefixLexicalOwners prefix}
          <- maybe [] pure (pvWorldSources variant)]

usesUnsealedSourceInputs :: Set.Set Module -> HscEnv -> GutsMemoEntry -> Bool
usesUnsealedSourceInputs inputs _ _ | Set.null inputs = False
usesUnsealedSourceInputs inputs env entry = any (`Set.member` keys)
  (homeInterfaceUsageOwners env (hm_iface (finalizedHomeModInfo
    (payloadFinalized (gmePayload entry)))))
  where
    keys = Set.map (\owner -> (unitString (moduleUnit owner),moduleNameString (moduleName owner))) inputs

-- Publication and reuse share the same unsealed-input closure. A successful
-- target cannot turn a source-less value alias into reusable source evidence.
admittedSourceMemoSnapshot :: PipelineVariant -> HscEnv -> GutsMemo -> GutsMemo
admittedSourceMemoSnapshot variant final snapshot = Map.filter
  ((`Set.notMember` refused) . payloadOwner . gmePayload) snapshot
  where
    unsealed = unsealedSourceInputs variant final
    indirect = Set.fromList [payloadOwner (gmePayload entry)
      | entry <- Map.elems snapshot, usesUnsealedSourceInputs unsealed final entry]
    refused
      | Set.null unsealed = Set.empty
      | otherwise = reverseDependencyClosure (sourceDependencyGraph (hsc_mod_graph final))
          (Set.union unsealed indirect)

-- Hash strongly connected dependency identities once. Each node retains a
-- fixed-size digest rather than a copy of its complete transitive closure.
dependencyIdentityDigests
  :: Ord key => (key -> BS.ByteString) -> Map.Map key [key]
  -> (Map.Map key HomeDependencyDigest, Int)
dependencyIdentityDigests own graph =
  (Map.map (sccDigests Map.!) nodeSccs, length components)
  where
    components = zip [0 :: Int ..] $ map members $ Graph.stronglyConnComp
      [(node,node,children) | (node,children) <- Map.toAscList graph]
    members (Graph.AcyclicSCC node) = [node]
    members (Graph.CyclicSCC nodes) = sort nodes
    nodeSccs = Map.fromList
      [(node,sccId) | (sccId,nodes) <- components, node <- nodes]
    outgoing sccId nodes = Set.toAscList $ Set.fromList
      [childScc | node <- nodes, child <- Map.findWithDefault [] node graph
        , Just childScc <- [Map.lookup child nodeSccs], childScc /= sccId]
    componentMap = Map.fromList components
    compute memo sccId = case Map.lookup sccId memo of
      Just digest -> (digest,memo)
      Nothing ->
        let nodes = componentMap Map.! sccId
            (children,memo') = foldl'
              (\(digests,known) child -> let (digest,known') = compute known child
                in (digest:digests,known'))
              ([],memo) (outgoing sccId nodes)
            digest = HomeDependencyDigest $ SHA256.hash $ BS.concat
              (map (frame . own) nodes ++ map (frame . digestBytes) (sort children))
        in (digest,Map.insert sccId digest memo')
    (_,sccDigests) = foldl'
      (\(_,memo) (sccId,_) -> compute memo sccId)
      (HomeDependencyDigest BS.empty,Map.empty) components
    digestBytes (HomeDependencyDigest bytes) = bytes
    frame bytes = BS8.pack (show (BS.length bytes) ++ ":") <> bytes

-- A node's implementation requirements and lexical edges both affect imported
-- types and instance/family/orphan availability. Lexical changes outside its
-- reachable closure do not alter this identity.
exactModuleDigests :: Maybe ExactScope -> Map.Map (String,String) HomeDependencyDigest
exactModuleDigests Nothing = Map.empty
exactModuleDigests (Just scope) = fst (dependencyIdentityDigests own graph)
  where
    originals = Map.fromList [((exactUnit artifact,exactModule artifact),
        (artifact {exactPath=""},packages,normalizeInterfaceEvidence <$> Map.lookup
          (exactUnit artifact,exactModule artifact) (scopeInterfaceEvidence scope)))
      | (artifact,_,packages) <- scopeInterfaces scope]
    values = Map.fromList [((exactUnit artifact,exactModule artifact),
        (artifact {exactPath=""},"",Just CheckedValueEvidence))
      | artifact <- scopeValueInterfaces scope]
    rows = Map.union originals values
    lexical = Map.fromList (scopeLexical scope)
    graph = Map.mapWithKey (\owner (artifact,_,_) -> nubOrd
      (exactRequirements artifact ++ Map.findWithDefault [] owner lexical)) rows
    own owner = BS8.pack (show (owner,rows Map.! owner,Map.lookup owner lexical))

-- | Diagnostic only: hex-render a digest for a 'tidepool-memo-cycle-graph'
-- line. Not used by any validity comparison, which compares the raw
-- 'HomeDependencyDigest' bytes directly.
hexBytes :: BS.ByteString -> String
hexBytes = concatMap hexByte . BS.unpack
  where hexByte byte = let rendered = showHex byte "" in replicate (2 - length rendered) '0' ++ rendered

-- CPP, splices, and quasiquoters can consume inputs outside the downsweep
-- source graph. TemplateHaskellQuotes alone only constructs syntax and does
-- not execute a compiler-time provider, so it remains memoizable.
hasUntrackedCompileTimeExecution :: DynFlags -> Bool
hasUntrackedCompileTimeExecution flags =
  hasUnconditionallyUntrackedCompileTimeExecution flags || xopt LangExt.QuasiQuotes flags

-- | Diagnostic only: which option in 'hasUntrackedCompileTimeExecution'
-- fired, for an exact no-reuse reason rather than a boolean. The first match
-- in the same order that function checks; a module can enable more than one
-- of these, in which case the trace names the first.
untrackedExtensionName :: DynFlags -> Maybe String
untrackedExtensionName flags
  | issue : _ <- pluginInputIssues flags = Just issue
  | gopt Opt_Pp flags = Just "external-preprocessor"
  | otherwise = case filter (`xopt` flags)
      [LangExt.Cpp, LangExt.TemplateHaskell, LangExt.QuasiQuotes] of
    (ext : _) -> Just (show ext)
    []        -> Nothing

-- External preprocessing, CPP, and TemplateHaskell splices can run arbitrary compile-time code with
-- no static bound on what they read (files, environment, 'Name'-based
-- 'reify' against other modules) or produce, so a module enabling either
-- always misses the memo. Actual quasiquote occurrences are handled separately
-- by the parser fact below, including when the syntax extension is enabled by default.
hasUnconditionallyUntrackedCompileTimeExecution :: DynFlags -> Bool
hasUnconditionallyUntrackedCompileTimeExecution flags =
  not (null (pluginInputIssues flags))
    || gopt Opt_Pp flags || any (`xopt` flags) [LangExt.Cpp, LangExt.TemplateHaskell]

-- | Parser evidence for whether fresh source executes a quasiquoter. Module
-- names and exported occurrences do not authenticate an implementation or its
-- compile-time inputs. Even a shipped quoter remains untracked here.
-- An unchanged source hash lets memo lookup retain the no-occurrence proof.
data QuasiQuoteUse = NoQuasiQuotes | HasQuasiQuotes
  deriving (Eq, Show)

classifyQuasiQuoteUse :: ParsedModule -> QuasiQuoteUse
classifyQuasiQuoteUse parsed
  | null occurrences = NoQuasiQuotes
  | otherwise = HasQuasiQuotes
  where
    occurrences = quasiQuoteOccurrences (ms_hspp_opts (pm_mod_summary parsed)) (pm_parsed_source parsed)

-- GHC enables dependency codegen from the QuasiQuotes extension alone. The
-- harness enables that syntax for every input, including inputs without a
-- quote. In a graph without other compile-time inputs, the parser can prove
-- that none of those dependencies will execute. Keep the syntax and load
-- profile; only suppress the executable backend that downsweep enabled.
-- Both this proof and load parse the immutable downsweep buffers. Missing
-- buffers, preprocessing, splices and plugins retain GHC's ordinary plan.
elideUnusedQuasiQuoteCodegen :: Bool -> ParsedModule -> ModuleGraph -> Ghc ModuleGraph
elideUnusedQuasiQuoteCodegen timing target graph
  | null quoteSummaries || null executable || any unsupported summaries = pure graph
  | any (backendWritesFiles . backend . ms_hspp_opts) executable = pure graph
  | any (isNothing . ms_hspp_buf) quoteSummaries = pure graph
  | otherwise = do
      parsed <- forM quoteSummaries $ \summary ->
        parseModuleWithImportRoot canonicalizePath (Just target) summary
      if any (not . null . occurrences) parsed
        then pure graph
        else do
          let narrowed = mapMG (\summary -> summary
                { ms_hspp_opts = (ms_hspp_opts summary) { backend = noBackend } }) graph
          current <- getSession
          setSession current { hsc_mod_graph = narrowed }
          liftIO (emitCount timing "quasiquote_codegen_elided_modules"
            (toInteger (length executable)))
          pure narrowed
  where
    summaries = [summary | ModuleNode _ summary <- mgModSummaries' graph]
    executable = filter (backendGeneratesCode . backend . ms_hspp_opts) summaries
    quoteSummaries = filter (xopt LangExt.QuasiQuotes . ms_hspp_opts) summaries
    unsupported summary =
      hasUnconditionallyUntrackedCompileTimeExecution (ms_hspp_opts summary)
        || xopt LangExt.StaticPointers (ms_hspp_opts summary)
    occurrences parsed = quasiQuoteOccurrences (ms_hspp_opts (pm_mod_summary parsed)) (pm_parsed_source parsed)

-- World checking admits quote syntax only after proving that its provider
-- cannot execute. The generated target borrows the same sealed parser proof
-- used by demand; other demanded modules are parsed from downsweep buffers.
-- Each source is proved before its renaming or code-generation phase.
admitWorldQuoteFreeModuleGraph :: Bool -> Maybe (Module,ParsedModuleDemand) -> Maybe ParsedModule -> ModuleGraph -> Ghc ModuleGraph
admitWorldQuoteFreeModuleGraph timing targetProof driverRoot graph = do
  forM_ summaries $ \summary -> do
    let flags = ms_hspp_opts summary
    when (hasUnconditionallyUntrackedCompileTimeExecution flags)
      (liftIO (throwIO (WorldModulePolicyFailure (ms_hspp_file summary) WorldUntrackedOptions)))
    when (xopt LangExt.StaticPointers flags && backendGeneratesCode (backend flags))
      (liftIO (throwIO (WorldModulePolicyFailure (ms_hspp_file summary) WorldCodeGeneration)))
    when (xopt LangExt.QuasiQuotes flags) $ case targetProof of
      Just (owner,_) | owner == ms_mod summary -> pure ()
      _ -> do
        when (isNothing (ms_hspp_buf summary))
          (liftIO (throwIO (WorldModulePolicyFailure (ms_hspp_file summary) WorldUntrackedOptions)))
        parsed <- parseModuleWithImportRoot pure driverRoot summary
        unless (classifyQuasiQuoteUse parsed == NoQuasiQuotes)
          (liftIO (throwIO (WorldModulePolicyFailure (ms_hspp_file summary) WorldUntrackedOptions)))
  -- Downsweep propagates the target's executable-backend requirement to
  -- dependencies even when those dependencies do not enable quote syntax.
  -- Authored codegen options were refused at FileArgs. Once every summary's
  -- compiler-time inputs are proved inert, lower only that derived backend.
  let narrowed = mapMG (\summary -> summary
        {ms_hspp_opts=(ms_hspp_opts summary) {backend=noBackend}}) graph
  current <- getSession
  setSession current {hsc_mod_graph=narrowed}
  liftIO (emitCount timing "world.quote_free_modules" (toInteger (length summaries)))
  pure narrowed
  where summaries = [summary | ModuleNode _ summary <- mgModSummaries' graph]

-- Diagnostic only; the typed parser fact owns reuse eligibility.
renderQuasiQuoteUse :: QuasiQuoteUse -> String
renderQuasiQuoteUse NoQuasiQuotes = "none"
renderQuasiQuoteUse HasQuasiQuotes = "untracked"

-- Facts needed even when a module contributes no executable body. Keeping
-- these separately lets an unchanged re-export or validation-only module
-- prove its dependents valid without retaining its compiler session graph.
data ModuleFacts = ModuleFacts
  { moduleFactReferences :: !(Set.Set Module)
    -- ^ Keep defining units until the current home compiler view selects
    -- its relation. A package module with the same name is another owner.
  , moduleFactPackageImports :: !PackageImportEvidence
  , moduleFactHasDependentFiles :: !Bool
  , moduleFactQuasiQuoteUse :: !QuasiQuoteUse
    -- ^ Diagnostic and gate input: see 'QuasiQuoteUse'. 'lookupValidMemo'
    -- consults a *previous* entry's copy of this field (never today's fresh
    -- parse) to decide whether a 'QuasiQuotes'-only module can still be
    -- treated as memoizable.
  }

-- Complete the observations before retaining them: a lazy reference walk or
-- a selector into ModuleFront would otherwise keep its desugared Core alive.
-- Package evidence is already issued; evaluating it performs no new admission.
captureModuleFacts :: Set.Set Module -> PackageImportEvidence -> Bool -> QuasiQuoteUse -> ModuleFacts
captureModuleFacts references packages dependent quotes =
  references `deepseq` packages `deepseq`
    ModuleFacts references packages dependent quotes

data ModuleOutput = ModuleOutput
  { moduleOutputModule :: !Module
  , moduleOutputBindingFacts :: !BindingFacts
  }

-- A private driver contributes the same source and binding facts as a HOME
-- module, but cannot enter a FinalizedModule, import roster or reusable memo.
data PrivateCompletion = PrivateCompletion !ModSummary !ModuleFacts !ModuleOutput !PrivateDriver

-- Target captures belong to this compile attempt, never a reusable dependency.
-- Preserve their laziness and the exact frontend that issued their types.
data TargetCaptureFacts = TargetCaptureFacts
  { targetCaptureOwner :: !Module
  , targetCaptureDisplay :: Maybe String
  , targetCapturePins :: [CheckedBinderPin]
  , targetCaptureResultType :: Maybe Type
  }

data TargetCaptureFailure = MissingTargetCapture | MismatchedTargetCapture
  deriving Show
instance Exception TargetCaptureFailure

requireTargetCapture :: Module -> IORef (Maybe TargetCaptureFacts)
  -> IO TargetCaptureFacts
requireTargetCapture owner reference = readIORef reference >>= \case
  Nothing -> throwIO MissingTargetCapture
  Just facts
    | targetCaptureOwner facts == owner -> pure facts
    | otherwise -> throwIO MismatchedTargetCapture

-- | Prepared STG and its canonical interface/Core owner remain paired.
data ModuleProduct = ModuleProduct
  { productFacts :: !ModuleFacts
  , productOutput :: ModuleOutput
  , productPrepared :: PreparedModule
  , productAllocation :: !(StableName PreparedModule)
  , productAcquisition :: AcquiredOriginalProduct
  }

-- The completion issuer chooses provenance once. A reused proof never gets
-- attached later to a different source frontend's finalization.
data AcquiredOriginalProduct
  = FreshCompletion !FreshSourceAdmission FinalizedModule
  | ReusedCanonical AdmittedFinalizedOriginal

-- Only the source completion issuer constructs this small ingress fact. Keep
-- parsed trees and phase environments out of dormant product provenance.
data FreshSourceAdmission = FreshSourceAdmission !Module !HscSource !Fingerprint !(Maybe FilePath)

productFinalized :: ModuleProduct -> FinalizedModule
productFinalized = acquiredOriginalFinalization . productAcquisition

acquiredOriginalFinalization :: AcquiredOriginalProduct -> FinalizedModule
acquiredOriginalFinalization acquisition = case acquisition of
  FreshCompletion _ original -> original
  ReusedCanonical original -> admittedOriginalModule original

data MemoPayload
  = ValidationOnly !ModuleFacts ModuleOutput AcquiredOriginalProduct
  | ExecutableProduct ModuleProduct

data GutsMemoEntry = GutsMemoEntry
  { gmeValidity :: MemoValidity
    -- The retained set is part of validity because it changes simplified
    -- Core before the compact output below is derived.
  , gmePayload :: MemoPayload
  , gmeCycle :: Word64
    -- ^ Diagnostic correlation with the cycle that recorded this entry.
  , gmeDirectWitnesses :: !(Map.Map HomeDependency HomeDependencyWitness)
    -- ^ Diagnostic only (TIDEPOOL_MEMO_TRACE): this module's direct
    -- dependency witnesses (selected path, content fingerprint) at the
    -- cycle that produced this entry. Retained so a later miss can report
    -- exactly which witness changed, and whether the change was in path,
    -- fingerprint, or both. Validity itself continues to compare
    -- 'memoHomeDependencies' (an opaque digest), never this map. Empty when
    -- tracing was disabled for the cycle that stored the entry.
  }

data ModuleObservation
  = CachedObservation ModSummary GutsMemoEntry
  | LoadedObservation LoadedModule
  | CanonicalObservation ModSummary CanonicalOriginalInput
  | HydratedObservation ModSummary HomeModInfo AdmittedSourceCandidate

-- A deferred canonical task may already own its prepared result. Its issuer's
-- reuse decision remains distinct from both pending lowering and a ready value.
data ModulePreparationTask
  = ReadyPreparedModule PreparedModule
  | PendingPreparedModule PreparedModuleTask
  | CanonicalPreparedModule PreparedBodyReuse PreparedModuleTask

observationSummary :: ModuleObservation -> ModSummary
observationSummary (CachedObservation summary _) = summary
observationSummary (LoadedObservation loaded) = loadedSummary loaded
observationSummary (CanonicalObservation summary _) = summary
observationSummary (HydratedObservation summary _ _) = summary

observationInterface :: ModuleObservation -> ModIface
observationInterface (LoadedObservation loaded) = hm_iface (finalizedHomeModInfo (loadedFinalized loaded))
observationInterface (CachedObservation _ entry) = hm_iface (finalizedHomeModInfo (payloadFinalized (gmePayload entry)))
observationInterface (CanonicalObservation _ input) = hm_iface (canonicalOriginalHome input)
observationInterface (HydratedObservation _ home _) = hm_iface home

observationBashQuoteInterface :: RequestIfaceDecoder -> HscEnv -> Map.Map (String,String) CanonicalInterfaceAdmission
  -> ModuleObservation -> IO (Maybe BashQuoteProducerObservation)
observationBashQuoteInterface decoder environment admissions observation = case observation of
  LoadedObservation loaded -> acquired (loadedAcquisition loaded)
  CachedObservation _ entry -> acquired $ case gmePayload entry of
    ValidationOnly _ _ acquisition -> acquisition
    ExecutableProduct product' -> productAcquisition product'
  CanonicalObservation _ input -> admitted (canonicalOriginalProof input)
  HydratedObservation _ _ candidate -> admitted (admittedCandidateProof candidate)
  where
    interface = observationInterface observation
    admitted proof = observeAdmittedBashQuoteInterface decoder environment admissions (ModuleInterfaceAdmission proof) interface
    acquired (FreshCompletion (FreshSourceAdmission owner kind source _) _) =
      pure (observeFreshBashQuoteInterface owner kind source interface)
    acquired (ReusedCanonical original) = admitted (admittedOriginalProof original)

observationFacts :: ModuleObservation -> IO ModuleFacts
observationFacts (CachedObservation _ entry) = pure (payloadFacts (gmePayload entry))
observationFacts (LoadedObservation loaded) = pure (loadedFacts loaded)
observationFacts (CanonicalObservation _ input) = evaluate (hydratedModuleFacts (canonicalOriginalPackages input))
observationFacts (HydratedObservation _ _ admitted) = evaluate $
  captureModuleFacts (Set.fromList
        [ mkModule (stringToUnit (Text.unpack (symbolUnit identity)))
            (mkModuleName (Text.unpack (symbolModule identity)))
        | group <- candidateGroups (admittedCandidateOriginal admitted)
        , global <- candidateGroupGlobals group
        , isNothing (candidateGlobalGeneration global), let identity = candidateGlobalIdentity global ]) (admittedCandidateRoots admitted) False NoQuasiQuotes

-- | One request-local aggregation of immutable finalized-owner facts.
--
-- The finalized-owner trace event reports counts and short path lists per
-- owner. These were previously recomputed by scanning the full module graphs,
-- observations, dependency evidence and prepared modules for each finalized
-- owner. Build the per-owner facts once under the enabled-trace branch so a
-- large finalized set does not rescan every immutable collection per owner.
-- Counts preserve list multiplicity, and the rendered path lists keep their
-- original order and truncation. There is no cross-request cache.
data FinalizedOwnerTrace = FinalizedOwnerTrace
  { finalizedOwnerFreshGraphCount :: !Int
  , finalizedOwnerSourceCaptureCount :: !Int
  , finalizedOwnerFreshPaths :: [FilePath]
  , finalizedOwnerSelectedWorldSource :: !Bool
  , finalizedOwnerObservations :: [String]
  , finalizedOwnerNativePrepared :: !Bool
  , finalizedOwnerDependencyNodes :: !Int
  , finalizedOwnerDependencyPaths :: [FilePath]
  , finalizedOwnerConsumedSources :: !Int
  }

emptyFinalizedOwnerTrace :: FinalizedOwnerTrace
emptyFinalizedOwnerTrace = FinalizedOwnerTrace 0 0 [] False [] False 0 [] 0

finalizedOwnerTraces
  :: ModuleGraph
  -> ModuleGraph
  -> [ModuleObservation]
  -> DependencyEvidence
  -> Maybe WorldSourceSelection
  -> [PreparedModule]
  -> Map.Map (String,String) FinalizedOwnerTrace
finalizedOwnerTraces freshGraph sourceCaptureGraph observations dependencies worldSources preparedModules =
  Map.fromSet assemble allKeys
  where
    ownerKey owner = (unitString (moduleUnit owner), moduleNameString (moduleName owner))

    graphFacts graph = foldl' step Map.empty (mgModSummaries' graph)
      where
        step acc (ModuleNode _ summary) =
          Map.insertWith combine k (1, files) acc
          where
            k = ownerKey (ms_mod summary)
            files = [take 256 source | Just source <- [ml_hs_file (ms_location summary)]]
            combine (countNew, filesNew) (countOld, filesOld) =
              (countNew + countOld, take 2 (filesOld ++ filesNew))
        step acc _ = acc

    freshFacts = graphFacts freshGraph
    sourceCaptureFacts = graphFacts sourceCaptureGraph
    freshCounts = fmap fst freshFacts
    freshPaths = fmap snd freshFacts
    sourceCaptureCounts = fmap fst sourceCaptureFacts

    selectedKeys = Set.fromList
      [ owner | WorldSourceSelection (WorldSourceBasis _ selected) _ _ _ _ <- maybe [] pure worldSources
      , selection <- maybe [] pure selected
      , (owner, _, _, _) <- selectedOriginalRows selection ]

    preparedKeys = Set.fromList [ownerKey (pmModule module') | module' <- preparedModules]

    observationLabels = foldl' step Map.empty observations
      where
        step acc observation =
          Map.insertWith (flip (++)) (ownerKey (ms_mod (observationSummary observation)))
            [label observation] acc
        label observation = case observation of
          CachedObservation _ entry -> "memo:" ++ show (gmeCycle entry)
          LoadedObservation {} -> "loaded"
          CanonicalObservation {} -> "canonical-input"
          HydratedObservation {} -> "admitted-candidate"

    dependencyFacts = foldl' step Map.empty (dependencyModules dependencies)
      where
        step acc node =
          Map.insertWith combine k (1, [source], Set.singleton source) acc
          where
            k = (dependencyModuleUnit node, dependencyModuleName node)
            source = dependencyModuleSource node
            combine (countNew, pathsNew, setNew) (countOld, pathsOld, setOld) =
              (countNew + countOld, pathsOld ++ pathsNew, setNew `Set.union` setOld)

    dependencySourceCounts = foldl' step Map.empty (dependencySources dependencies)
      where
        step acc source = Map.insertWith (+) (dependencySourcePath source) 1 acc

    allKeys = Set.unions
      [ Map.keysSet freshFacts
      , Map.keysSet sourceCaptureFacts
      , selectedKeys
      , preparedKeys
      , Map.keysSet observationLabels
      , Map.keysSet dependencyFacts ]

    assemble k = FinalizedOwnerTrace
      (Map.findWithDefault 0 k freshCounts)
      (Map.findWithDefault 0 k sourceCaptureCounts)
      (Map.findWithDefault [] k freshPaths)
      (Set.member k selectedKeys)
      (Map.findWithDefault [] k observationLabels)
      (Set.member k preparedKeys)
      dependencyNodes dependencyPaths consumedSources
      where
        (dependencyNodes, dependencyPathsAll, dependencyPathSet) =
          Map.findWithDefault (0, [], Set.empty) k dependencyFacts
        dependencyPaths = map (take 256) (take 2 dependencyPathsAll)
        consumedSources = sum [Map.findWithDefault 0 path dependencySourceCounts
          | path <- Set.toList dependencyPathSet]

-- Checked HPT metadata alone has no admitted native outline. Executable
-- observations add their already authenticated candidate demand above.
hydratedModuleFacts :: PackageImportEvidence -> ModuleFacts
hydratedModuleFacts roots = captureModuleFacts Set.empty roots False NoQuasiQuotes

payloadFacts :: MemoPayload -> ModuleFacts
payloadFacts (ValidationOnly facts _ _) = facts
payloadFacts (ExecutableProduct moduleProduct) = productFacts moduleProduct

payloadProduct :: MemoPayload -> Maybe ModuleProduct
payloadProduct (ValidationOnly _ _ _) = Nothing
payloadProduct (ExecutableProduct moduleProduct) = Just moduleProduct

payloadLoaded :: ModSummary -> MemoPayload -> LoadedModule
payloadLoaded summary (ValidationOnly facts output acquisition) =
  LoadedModule summary facts output acquisition
payloadLoaded summary (ExecutableProduct product') =
  LoadedModule summary (productFacts product') (productOutput product') (productAcquisition product')

payloadFinalized :: MemoPayload -> FinalizedModule
payloadFinalized (ValidationOnly _ _ acquisition) = acquiredOriginalFinalization acquisition
payloadFinalized (ExecutableProduct product') = productFinalized product'

payloadOwner :: MemoPayload -> Module
payloadOwner (ValidationOnly _ output _) = moduleOutputModule output
payloadOwner (ExecutableProduct product') = moduleOutputModule (productOutput product')

requireProduct :: LoadedModule -> Maybe PreparedModule -> Ghc ModuleProduct
requireProduct loaded (Just prepared) = do
  allocation <- liftIO (evaluate prepared >>= makeStableName)
  pure (ModuleProduct (loadedFacts loaded) (loadedOutput loaded) prepared allocation (loadedAcquisition loaded))
requireProduct _ Nothing = liftIO $ ioError $ userError
    "executable compilation produced no prepared module"

-- Resolved direct imports include unused, instance-only and compiler-inserted
-- package imports; interface dependencies alone do not retain that boundary.
directPackageImports :: PackageRootSource -> HscEnv -> TcGblEnv -> IO PackageImportEvidence
directPackageImports source env tcg = do
  let imported = Map.keys (imp_mods (tcg_imports tcg))
      selected = [owner | owner <- imported
        , not (isHomeUnit (hsc_home_unit env) (moduleUnit owner))
        , owner /= gHC_PRIM]
  roots <- forM selected $ \owner -> do
    witness <- packageImportRootUsing source env owner
    either (ioError . userError . ("direct package import unavailable: " ++)) pure witness
  pure (PackageImportEvidence (Set.toAscList (Set.fromList roots))
    [CompilerPrimitive | gHC_PRIM `elem` imported])

frontFacts :: ModuleFront -> IO ModuleFacts
frontFacts front = evaluate (captureModuleFacts
  (mfReferencedModules front) (mfPackageImports front)
  (mfHasDependentFiles front) (mfQuasiQuoteUse front))

type GutsMemo = Map.Map ModuleName GutsMemoEntry

-- | One compile cycle in an already-open 'Ghc' session. Loaded sources
-- finalize in the typed phase hooks; deferred sources finalize in dependency
-- order before their importers. The caller owns session bootstrap and decides
-- whether the immutable module memo survives this cycle.
--
-- 'CycleState' carries immutable completed versions from its universe owner.
-- Each attempt has a private EPS/finder/home view and selects only versions
-- validated against the current source and exact imported environment.
--
-- 'retained' is the immutable per-request index used by both the plugin's
-- recompilation fingerprint and the prepared memo's module validity check.

runCompileCycle
  :: PipelineSelection result -> CycleState
  -> RetainedContext -> Maybe String -> Bool -> Word64 -> Double -> Maybe ResourceTimingStart -> PipelineVariant -> FilePath -> Ghc result
runCompileCycle selection cycleState retained incarnation timing requestIdentity sessionT0 setupResources variant path =
  reifyGhc $ \session -> withCompilerTiming CompileCycle $ \workTiming ->
  reflectGhc (withCycleHooks $ withCompilerViewDirectory $ \interfaceViews -> do
    phaseHomeLogger <- liftIO (readLogger "tidepool.compiler.phase_home")
    phaseWorkRef <- liftIO (newIORef (PhasePreparationWork 0 0 0 0 0))
    let recordPhaseWork update = atomicModifyIORef' phaseWorkRef (\work -> (update work, ()))
        measureGhc :: CompilerTimingPhase -> Ghc a -> Ghc a
        measureGhc phase action = reifyGhc $ \active ->
          measureCompilerTimingPhase workTiming phase (reflectGhc action active)
    compilerViewDirectory <- liftIO (compilerInterfaceDirectory interfaceViews)
    completionRecoveryRef <- liftIO (newIORef Nothing)
    let packageFinder = cyclePackageFinder cycleState
    forM_ (pvExactScope variant) $ \scope ->
      case compilerProducerFor variant of
        Nothing -> liftIO (throwIO CompilerProducerUnavailable)
        Just producer -> unless (producer == scopeProducerSha256 scope)
          (liftIO (throwIO CompilerProducerScopeMismatch))
    unless (typedPlanFor selection == typedPurposePlan (pvPurpose variant)) $
      liftIO (throwIO SegmentPlanPurposeMismatch)
    when (isJust (typedPlanFor selection) && isNothing (typedPreparationFor selection)) $
      liftIO (throwIO MissingSegmentPreparation)
    memoTrace <- liftIO readMemoTraceEnabled
    sourceReuseDisabled <- liftIO sourceReuseDisabledForRequest
    disabledSourceOwnersRef <- liftIO (newIORef Set.empty)
    bodyReuseDisabled <- liftIO ((== Just "1") <$> lookupEnv "TIDEPOOL_DISABLE_BODY_REUSE")
    disabledPreparedOwnersRef <- liftIO (newIORef Set.empty)
    let interpreterAttempt = cycleInterpreterAttempt cycleState
    let usesInterpreter = not (isWorldCell variant)
        markInterpreterMutation = when usesInterpreter (writeIORef interpreterAttempt InterpreterMutationPending)
    let reuseContext = ReuseContext requestIdentity (compilePurposeLabel (pvPurpose variant))
        reuseOwner summary = Just (ReuseModule (unitString (moduleUnit (ms_mod summary)))
          (moduleNameString (ms_mod_name summary)) SourceFingerprint (show (ms_hs_hash summary)))
        reuseEvent stage decision reason summary = do
          disabled <- readIORef disabledSourceOwnersRef
          let actualReason
                | decision == ReuseWork
                , stage `elem` [SourceFrontend,FinalizedCore,Interface]
                , ms_mod summary `Set.member` disabled = CacheDisabled
                | otherwise = reason
          emitReuse timing reuseContext stage decision actualReason (reuseOwner summary) 1 Nothing
    let executionGrant = executionGrantFor selection
        preparation = selectionKind selection
        captureProducts = capturesProductInterfaces selection
        candidateManifest = candidateManifestFor selection
        memoRef = cycleMemo cycleState
        capturedCandidates = cycleCandidates cycleState
    originalMetaHook <- runMetaHook . hsc_hooks <$> getSession
    -- Observe the actual splice evaluator, including audited quasiquoters,
    -- without adding an authored effect that would change cacheability.
    -- withCycleHooks restores the delegate on every exit from this request.
    when timing $ do
      current <- getSession
      let delegate = fromMaybe defaultRunMeta originalMetaHook
          observe request expression = do
            owner <- tcg_mod <$> getGblEnv
            let unit = unitString (moduleUnit owner)
                name = moduleNameString (moduleName owner)
                ownerSha = hexBytes (SHA256.hash (TextEncoding.encodeUtf8 (Text.pack (show (unit,name)))))
            liftIO $ compilerDiagnostic ("tidepool-meta-execution request=" ++ show requestIdentity
              ++ " owner_sha256=" ++ ownerSha
              ++ " unit=" ++ show (take 128 unit) ++ " module=" ++ show (take 128 name)
              ++ " owner_truncated=" ++ show (length unit > 128 || length name > 128))
            delegate request expression
      setSession current {hsc_hooks=(hsc_hooks current) {runMetaHook=Just observe}}
    forM_ (pvExactScope variant) $ \scope -> do
      liftIO (validateExactScopeRequest scope)
      env <- getSession
      verified <- liftIO (validateExactScopeEnvironment env scope)
      either (liftIO . ioError . userError) pure verified
    capturedTarget <- forM (pvGeneratedScaffold variant) $ \recipe ->
      case pvWorldSources variant of
        Just inputs
          | let source = capturedGeneratedImportSource (moduleDemandCapturedImports (wsibDemand inputs))
          , isJust (capturedResidentBody source) -> pure source
        _ -> liftIO (captureGeneratedScaffoldSource recipe path) >>= either (liftIO . fail) pure
    let held = pvWorldNamespace variant
        capturedRoot = capturedSource variant path
        provenance = case held of
          Nothing -> DiskInputs
          Just inputs -> HeldInputs (worldNamespace inputs) capturedTarget
    if capturedRoot then setTargets [] else do
      target <- guessTarget path Nothing Nothing
      capturedTargetInput <- case capturedTarget of
        Nothing -> pure target
        Just captured -> do
          now <- liftIO (maybe (getModificationTime path) (const getCurrentTime) (capturedResidentBody captured))
          pure target {targetContents=Just
            (stringToStringBuffer (Text.unpack (capturedGeneratedScaffoldText captured)),now)}
      setTargets [capturedTargetInput]
    -- Install diagnostic capture before load/typecheck. Target warnings become
    -- part of a successful result; all source errors remain available if 'load'' reports
    -- only a 'Failed' flag rather than throwing a 'SourceError'.
    warnRef <- liftIO (newIORef [])
    errorRef <- liftIO (newIORef [])
    preparedSiblingsRef <- liftIO (newIORef Map.empty)
    productInterfacesRef <- liftIO (newIORef Map.empty)
    finalizedModulesRef <- liftIO (newIORef Map.empty)
    deferredSourcesRef <- liftIO (newIORef Map.empty)
    acquiredCanonicalOriginalsRef <- liftIO (newIORef Map.empty)
    worldNativeInputsRef <- liftIO (newIORef Map.empty)
    nativeInputBasisRef <- liftIO (newIORef Nothing)
    loadedModulesRef <- liftIO (newIORef Map.empty)
    targetEnvironmentRef <- liftIO (newIORef Nothing)
    targetCaptureRef <- liftIO (newIORef Nothing)
    targetImportFrontendRef <- liftIO (newIORef Nothing)
    targetTypedSegmentRef <- liftIO (newIORef Nothing)
    typedSessionInterfacesRef <- liftIO (newIORef [])
    typedSessionEnvironmentRef <- liftIO (newIORef Nothing)
    handlerDiagnostics <- liftIO captureDiagnosticScope
    loadFailureOwner <- liftIO (LoadFailureOwner <$> newIORef Nothing)
    -- One cycle owns both capture and routing. A nested GHC action that
    -- restores the previous hook must not leave a private sink installed.
    pushLogHookM (diagnosticCollectorHook SourceErrors path warnRef errorRef
      . privateLogHook handlerDiagnostics)
    -- Downsweep may select the interpreter for splice dependencies and enable
    -- IgnoreInterfacePragmas. Canonical summaries restore the interface policy
    -- before any shared package interface is demanded. Package unfoldings and
    -- home type identities remain available without an EPS flush.
    previous <- getSession
    let headerBasis = if sourceReuseDisabled then Nothing else held
        excluded = pvDownsweepExcludes variant
        qualified = pvWorldSources variant >>= wsibQualifiedGraph
        prefix = "world.cell.source_headers_"
        offer = case pvWorldSources variant of
          Just inputs | isJust headerBasis, isJust capturedTarget
            , null (mgModSummaries' (hsc_mod_graph previous)), not (wholeGraphDiagnostics (hsc_dflags previous)) ->
              case qualified of
                Just graph -> do
                  -- Qualification owns the current HMIs. Lend only the
                  -- resolution and digest layout, under the exact captured
                  -- source domain and the same complete physical graph.
                  let layout = do
                        basis <- headerBasis
                        WorldSupportAttempt _ required (Just (SelectedWorldSupport issued owners _ _ prior)) _
                          <- worldSupportAttempt basis
                        guard (issued == worldHeaderPolicy basis
                          && eligibleWorldSupport basis required excluded owners
                          && Set.fromList [ms_mod_name summary | ModuleNode _ summary <- mgModSummaries' graph] == owners)
                        prior
                  pure (Just (graph,layout))
                Nothing | isJust (capturedTarget >>= capturedResidentBody)
                    || (null (worldImportEntries (wsibImports inputs)) && null excluded) ->
                  selectedWorldGraph headerBasis excluded
                _ -> pure Nothing
          _ -> pure Nothing
        discovered graph = (graph,Nothing)
    (physicalGraph,offeredLayout) <- timeDetailPhase timing "ghc_setup" "source_downsweep" $ case held of
      Nothing -> discovered <$> withSourcePreprocessing (checksPublicModule selection) path (Just warnRef)
        (depanalSourceModules excluded)
      Just inputs | capturedRoot -> do
        file <- maybe (liftIO (throwIO WorldQueryCorrupt)) pure (WS.lookupSource (worldNamespace inputs) path)
        let name = mkModuleName (map (\c -> if c == pathSeparator then '.' else c)
                     (dropExtension (WS.sourceRelative file)))
        discovered <$> WG.loadWorldSourceGraph (worldGraph prefix inputs) excluded [name] (mkModuleGraph [])
      Just inputs -> do
        let sourceGraph = worldGraph prefix inputs
        closed <- liftIO (WG.clearWorldSearch previous)
        setSession closed
        resident <- case capturedTarget of
          Just source | isJust (capturedResidentBody source), isNothing (runPhaseHook (hsc_hooks closed))
              , not (wholeGraphDiagnostics (hsc_dflags closed)) ->
            liftIO (WG.residentDriverGraph sourceGraph closed path (capturedGeneratedScaffoldBytes source))
          _ -> pure Nothing
        driver <- case resident of
          Just graph -> do
            liftIO (emitCount timing "world.cell.resident_driver_summaries" 1)
            pure graph
          Nothing -> withSourcePreprocessing True path (Just warnRef) (depanalSourceModules excluded)
        offered <- offer
        let counter = if isJust qualified then "world.cell.qualified_driver_" else "world.cell.committed_driver_"
            join (support,layout) = do
              let names = [ms_mod_name summary | ModuleNode _ summary <- mgModSummaries' support]
              guard (all (`notElem` excluded) names)
              (joined,matched) <- joinQualifiedDriver support layout driver
              pure (joined,length names,matched)
        liftIO $ forM_ offered $ \_ -> emitCount timing (counter ++ "attempts") 1
        case offered >>= join of
          Just (graph,count,layout) -> do
            installed <- WG.installWorldDriverGraph sourceGraph excluded driver graph
            if installed then do
              liftIO (emitCount timing (counter ++ "reused_modules") (toInteger count))
              pure (graph,layout)
            else discovered <$> WG.loadWorldSourceGraph sourceGraph excluded [] driver
          Nothing -> discovered <$> WG.loadWorldSourceGraph sourceGraph excluded [] driver
    modGraphDownsweep <- timeDetailPhase timing "ghc_setup" "source_locations" $
      stabilizeSourceLocations (capturedSource variant) physicalGraph
    targetOwner <- liftIO (targetModuleFor variant modGraphDownsweep path)
    targetSummary <- case [summary | ModuleNode _ summary <- mgModSummaries' modGraphDownsweep
        , ms_mod summary == targetOwner, ms_hsc_src summary == HsSrcFile] of
      [summary] -> pure summary
      _ -> liftIO (fail "import admission lacks its unique actual root summary")
    when (checksPublicModule selection || isWorldCell variant) $ liftIO $
      requireWorldHeaderPolicy WorldDownsweepGraph (ms_hspp_file targetSummary)
        (hsc_dflags previous) (ms_hspp_opts targetSummary)
    driverTarget <- timeDetailPhase timing "ghc_setup" "target_parse" $
      withTargetWarningCollector path warnRef errorRef $
        parseModule (targetSummary {ms_hspp_opts=canonicalizeDFlags (ms_hspp_opts targetSummary)})
    discoveryEnvironment <- getSession
    policyTarget <- if isWorldCell variant && isJust capturedTarget
      then pure (Just targetOwner)
      else pure Nothing
    targetQuoteProof <- case (pvWorldSources variant,capturedTarget,policyTarget) of
      (Just (WorldSourceInputBasis {wsibDemand=proof}),Just captured,Just owner)
        | moduleDemandMatchesSource proof
            (capturedGeneratedScaffoldPath captured)
            (capturedGeneratedScaffoldBytes captured) -> pure (Just (owner,proof))
        | otherwise -> liftIO (throwIO WorldCellCorrupt)
      (Nothing,_,_) -> pure Nothing
      _ -> liftIO (throwIO WorldCellCorrupt)
    modGraphRaw <- timeDetailPhase timing "ghc_setup" "graph_policy" $ if checksPublicModule selection || isWorldCell variant
      then admitWorldQuoteFreeModuleGraph timing targetQuoteProof (Just driverTarget) modGraphDownsweep
      else elideUnusedQuasiQuoteCodegen timing driverTarget modGraphDownsweep
    completedWorldSources <- timeDetailPhase timing "ghc_setup" "world_import_basis" $ forM (pvWorldSources variant) $ \inputs -> withHeldWorldSourceRefusal $ do
      (completed,hydrated) <- completeWorldImportBasis (wsibSourceHeaders inputs) (wsibAccumulated inputs) (wsibOwner inputs)
        discoveryEnvironment (wsibFacts inputs) (wsibDeclarations inputs) (wsibIntents inputs)
        (wsibDemand inputs) (wsibImports inputs) (wsibHydratedImports inputs) modGraphRaw
      setSession (hydratedExactEnvironment hydrated)
      pure inputs {wsibImports=completed,wsibHydratedImports=hydrated}
    let completedVariant = variant {pvSourceRoute=maybe (pvSourceRoute variant) CellRoute completedWorldSources}
        packageSource = maybe observationPackageSource worldPackageSource (pvWorldNamespace completedVariant)
        shippedSources = maybe PhysicalSources (CapturedSources . worldNamespace) (pvWorldNamespace variant)
    importEnvironment <- getSession
    let closedSupport inputs = plainWorldSources inputs || case worldImportValidatedSources (wsibImports inputs) of
          [batch] | isJust (validatedReusableHomes batch)
            , WorldPrefixLexicalOwners prefix <- wsibPrefix inputs
            , Map.null prefix
            , let members = Map.keysSet (validatedOriginalSourceModules batch)
            , members == Map.keysSet (worldImportTypeInputs (wsibImports inputs))
            , members == Map.keysSet (worldImportCandidates (wsibImports inputs)) ->
                members `Set.isSubsetOf` Set.fromList [(unitString (moduleUnit owner),moduleNameString (moduleName owner))
                  | ModuleNode _ summary <- mgModSummaries' modGraphRaw
                  , let owner = ms_mod summary, owner /= targetOwner]
          _ -> False
        driverLayout = do
          layout <- offeredLayout
          inputs <- completedWorldSources
          guard (closedSupport inputs && layoutDriverImports layout == driverImports targetSummary)
          pure layout
    (sourceObservation,observedWorldSources) <- timeDetailPhase timing "ghc_setup" "source_observation" $ liftIO $ case completedWorldSources of
      Nothing -> do
        observation <- observeSourceGraph provenance importEnvironment modGraphRaw
        pure (observation,Nothing)
      Just inputs -> do
        let sources = worldNamespace (wsibSourceHeaders inputs)
        (reached,observed) <- worldQualifiedSourceGraph sources (wsibImports inputs) modGraphRaw
        observation <- case driverLayout of
          Just layout -> observeWorldDriver provenance path targetSummary reached layout
          Nothing -> observeSourceGraph provenance importEnvironment reached
        pure (observation,Just inputs {wsibImports=observed})
    importContext <- case (pvExactScope completedVariant,pvWorldSources completedVariant) of
          (Just scope,Nothing) -> pure (FiniteImportContext scope)
          (Nothing,Just (WorldSourceInputBasis {wsibFacts=facts,wsibImports=imports,wsibPrefix=WorldPrefixLexicalOwners prefix})) -> do
            let lexical = worldImportSelection imports
            pure (WorldImportContext (worldInputsIdentityBytes facts) (worldInputsCompilerIdentityBytes facts)
              (worldInputsBindingScope facts) (worldLexicalImportGraph lexical)
              (Map.toAscList prefix))
          (Nothing,Nothing) -> pure OrdinaryImportContext
          _ -> liftIO (throwIO CheckedPurposeMismatch)
    scopedImports <- scopedImportAdmission completedVariant requestIdentity incarnation targetOwner targetSummary importContext
    matchedImports0 <- timeDetailPhase timing "ghc_setup" "import_matching" $ liftIO (matchImportAdmission scopedImports driverTarget importEnvironment)
    when (checksPublicModule selection || isWorldCell completedVariant) $
      forM_ [summary | ModuleNode _ summary <- mgModSummaries' modGraphRaw] $ \summary -> liftIO $ do
        requireWorldHeaderPolicy WorldDownsweepGraph (ms_hspp_file summary) (hsc_dflags previous) (ms_hspp_opts summary)
        when (isReservedSessionModuleName (moduleNameString (ms_mod_name summary))
            && Just (ms_mod summary) /= policyTarget)
          (throwIO (WorldModulePolicyFailure (ms_hspp_file summary) WorldPrivateModule))
    forM_ (pvExactScope completedVariant) $ \scope -> do
      let exactNames = Set.fromList [mkModuleName (exactModule iface)
            | (iface, _, _) <- scopeInterfaces scope]
      when (any (\node -> case node of
          ModuleNode _ summary -> ms_mod_name summary `Set.member` exactNames
          _ -> False) (mgModSummaries' modGraphDownsweep)) $
        liftIO $ ioError $ userError "fresh source collides with an admitted exact owner"
    let targetName = moduleName targetOwner
        -- Resident statements are absent from the support module's buffer.
        -- Carry the actual quote observation into the reuse eligibility fact.
        frontendQuasiQuotes parsed
          | ms_mod (pm_mod_summary parsed) == targetOwner
          , Just inputs <- pvWorldSources completedVariant
          , moduleDemandHasBashQuotes (wsibDemand inputs) = HasQuasiQuotes
          | otherwise = classifyQuasiQuoteUse parsed
        checkFrontend env summary parsed transformed =
          withNativeTypecheckRecovery completedVariant targetName env summary parsed $
            case typedPlanFor selection of
              Just typedPlan | ms_mod summary == targetOwner && isWorldCell completedVariant -> do
                ((tcg, expression), warnings) <- typecheckSegmentExpressionWithDiagnostics env typedPlan transformed
                emitCount timing "world.cell.checked_expressions" 1
                let combined = case pvWorldSources completedVariant of
                      Just inputs -> unionMessages (residentBodyWarnings (wsibDemand inputs)) warnings
                      Nothing -> warnings
                pure ((tcg, Just expression), combined)
              _ -> do
                ((tcg, _), warnings) <- typecheckNativeModuleWithDiagnostics env transformed
                pure ((tcg, Nothing), warnings)
        prepareTypedTarget loggerFor checkerAdmissions originAdmissions summary env tcg expression = case typedPlanFor selection of
          Just typedPlan | ms_mod_name summary == targetName -> do
            prepare <- maybe (throwIO MissingSegmentPreparation) pure (typedPreparationFor selection)
            validateSegmentChecker shippedSources checkerAdmissions typedPlan env
            segment <- case expression of
              Just checked -> captureTypedExpression
                (env { hsc_logger = loggerFor env summary }) checked
              Nothing | isWorldCell completedVariant -> throwIO MissingLoadedFrontend
              Nothing -> captureTypedSegment typedPlan env tcg
            -- GHC Make can turn a hook exception into a failed load and a
            -- diagnostic. This request owns the preparation callback's exact
            -- refusal or cancellation, independently of source diagnostics.
            (hydrated, globals, interfaces) <- (do
              let roots = [stabilizeEffectRows (typedCaptureType captured)
                    | item <- pendingSegmentItems segment, captured <- typedItemCaptures item]
              admitted <- if hostBindingOriginsRequired roots then originAdmissions else pure Map.empty
              prepare packageSource shippedSources env admitted segment)
              `catch` \(failure :: SomeException) -> do
                recordLoadFailure loadFailureOwner (TypedTargetPreparation targetName)
                  (case fromException failure :: Maybe SomeAsyncException of
                    Just _ -> CanonicalLoadCancellation failure
                    Nothing -> CanonicalLoadPreparationFailure failure)
                throwIO failure
            closed <- closeTypedSegment hydrated globals segment
            writeIORef typedSessionInterfacesRef interfaces
            writeIORef typedSessionEnvironmentRef (Just hydrated)
            modifyIORef' (tcg_keep tcg) (`extendNameSetList`
              (mapMaybe (fmap idName . typedItemRoot) (pendingSegmentItems closed)
                ++ map idName (pendingSegmentSupportRoots closed)))
            pure (hydrated, Just closed)
          _ -> pure (env, Nothing)
        installSegment _ Nothing guts = pure guts
        installSegment env (Just pending) guts = do
          (segment, installed) <- installTypedSegmentRoots env pending guts
          writeIORef targetTypedSegmentRef (Just segment)
          pure installed
        includeTypedSession final = do
          hydrated <- readIORef typedSessionEnvironmentRef
          interfaces <- readIORef typedSessionInterfacesRef
          pure $ case hydrated of
            Nothing -> final
            Just env -> hscUpdateHPT (\home -> foldl (\table (owner,_) ->
              maybe table (\entry -> addToHpt table (moduleName owner) entry)
                (lookupHpt (hsc_HPT env) (moduleName owner))) home
              (map capturedSessionInterface interfaces)) final

    -- Module names do not identify generated content across independent
    -- requests. A memo hit therefore requires the current source hash and
    -- the selected path/fingerprint closure of every home import. The
    -- closure matters for SOURCE imports because boot summaries are not in
    -- the executable memo walk: an import inside a .hs-boot must still
    -- invalidate its ordinary importer. Ordinary dependencies additionally
    -- propagate compile validity in summary order below.
    let exactIdentities = exactModuleDigests (pvExactScope completedVariant)
        unsealedInputs = unsealedSourceInputs completedVariant previous
        unsealedClosure
          | Set.null unsealedInputs = Set.empty
          | otherwise = reverseDependencyClosure (sourceDependencyGraph modGraphRaw) unsealedInputs
        homeImportKey modSum (qualifier,locatedName) = case qualifier of
          NoPkgQual -> Just (unitString (moduleUnit (ms_mod modSum)),moduleNameString (unLoc locatedName))
          ThisPkg unit -> Just (unitIdString unit,moduleNameString (unLoc locatedName))
          OtherPkg _ -> Nothing
        exactImportEnvironment modSum = Map.restrictKeys exactIdentities (Set.fromList
          (catMaybes (map (homeImportKey modSum) (ms_textual_imps modSum ++ ms_srcimps modSum))))
        incarnationFor modSum
          | isJust (parseSessionModule (moduleNameString (ms_mod_name modSum))) = incarnation
          | otherwise = Nothing
        summaryDependency summary = HomeDependency (ms_mod_name summary)
              (if ms_hsc_src summary == HsBootFile
                then BootHomeSource else OrdinaryHomeSource)
        summaryByDependency = Map.fromList
          [ (summaryDependency summary, summary)
          | ModuleNode _ summary <- mgModSummaries' modGraphRaw
          ]
        summaryFingerprints = Map.map
          (\summary -> HomeDependencyWitness
            (normalise <$> ml_hs_file (ms_location summary))
            (ms_hs_hash summary))
          summaryByDependency
        importedDependencies kind imports =
          [ dependency
          | (_, locatedName) <- imports
          , let dependency = HomeDependency (unLoc locatedName) kind
          , dependency `Map.member` summaryFingerprints
          ]
        summaryDependencies summary =
             importedDependencies OrdinaryHomeSource (ms_textual_imps summary)
          ++ importedDependencies BootHomeSource (ms_srcimps summary)
        dependencyGraph = Map.mapWithKey
          (\dependency summary ->
            (summaryFingerprints Map.! dependency, summaryDependencies summary))
          summaryByDependency
        -- Request rewrites are target-only and targets are never published.
        -- Reusable dependencies keep their authored import closure; imported
        -- exact versions include indirect type, instance and orphan owners.
        summaryPolicies = Map.map (\summary -> BS8.pack (show
          (moduleUnfoldingPolicyFor (ms_mod summary) retained,incarnationFor summary,
           [(owner,hexBytes bytes) | (owner,HomeDependencyDigest bytes) <-
             Map.toAscList (exactImportEnvironment summary)]))) summaryByDependency
        -- No support node can refer to this generated driver. The only
        -- new digest would be its own, which no witness requests. Keep
        -- diagnostic mode's complete digest inventory.
        supportDigests = do
          layout <- driverLayout
          guard (not memoTrace && Map.null exactIdentities
            && Map.foldrWithKey (\owner prior more -> moduleUnfoldingPolicyFor owner retained == prior && more)
              True (layoutPolicies layout))
          pure (layoutDependenciesByOwner layout)
        (dependencyDigests, digestComputations) = case supportDigests of
          Just known -> (known,0)
          Nothing -> homeDependencyDigests dependencyGraph summaryPolicies
        directDependencyKeys modSum = Set.fromList
          ( importedDependencies OrdinaryHomeSource (ms_textual_imps modSum)
         ++ importedDependencies BootHomeSource (ms_srcimps modSum))
        homeDependencyWitnesses modSum = Map.restrictKeys dependencyDigests
          (directDependencyKeys modSum)
        directHomeDeps modSum = Set.fromList
          [ mn
          | (_, lmn) <- ms_textual_imps modSum
          , let mn = unLoc lmn
          , HomeDependency mn OrdinaryHomeSource `Map.member` summaryFingerprints
          ]
        -- Diagnostic only (TIDEPOOL_MEMO_TRACE): the raw per-dependency
        -- witnesses (path, fingerprint) behind 'homeDependencyWitnesses'
        -- opaque digest, retained on the memo entry so a later miss can
        -- name exactly which dependency's witness changed.
        directWitnesses modSum = Map.restrictKeys summaryFingerprints
          (directDependencyKeys modSum)
        -- The strict memo field must not retain a thunk over the graph
        -- when this cycle did not opt in to witness diagnostics.
        memoDiagnosticWitnesses modSum
          | memoTrace = directWitnesses modSum
          | otherwise = Map.empty
        dependencyEdgeCount = sum
          [ length children | (_, children) <- Map.elems dependencyGraph ]
    when (isNothing supportDigests) $ liftIO $
      stageWorldSupport headerBasis (pvWorldSources variant) targetSummary modGraphDownsweep
        (if Map.null exactIdentities && maybe False closedSupport completedWorldSources
          then detachDriverLayout retained dependencyDigests targetSummary sourceObservation
          else Nothing)
    liftIO $ forM_ supportDigests $ \known ->
      emitCount timing "world.cell.extended_driver_dependencies" (toInteger (Map.size known))
    when timing $ liftIO $ compilerDiagnostic $
      "tidepool-dependency-witness nodes=" ++ show (Map.size dependencyGraph)
        ++ " direct_edges=" ++ show dependencyEdgeCount
        ++ " digest_computations=" ++ show digestComputations
    validThisCycleRef <- liftIO (newIORef (Map.empty :: Map.Map ModuleName Bool))
    executableValidRef <- liftIO (newIORef (Map.empty :: Map.Map ModuleName Bool))
    dropMemoInterface <- liftIO (lookupEnv "TIDEPOOL_TEST_DROP_MEMO_INTERFACE")
    -- The plugin and memo consume the same complete module-local policy.
    -- Policies of imported definitions reach a consumer through dependency
    -- witnesses, rather than a request-wide retained-set fingerprint.
    let unfoldingPolicyFor modSum = moduleUnfoldingPolicyFor (ms_mod modSum) retained
        exactUsages finalized = Map.restrictKeys exactIdentities (Set.fromList
          (homeInterfaceUsageOwners previous (hm_iface (finalizedHomeModInfo finalized))))
        memoValidity modSum finalized = MemoValidity
          (ms_hs_hash modSum) (unfoldingPolicyFor modSum) (homeDependencyWitnesses modSum)
          (incarnationFor modSum) (exactImportEnvironment modSum) (exactUsages finalized)
        sameExactEnvironment modSum validity =
          memoExactImportEnvironment validity == exactImportEnvironment modSum
          && all (\(owner,digest) -> Map.lookup owner exactIdentities == Just digest)
            (Map.toList (memoExactUsages validity))
        sourceExecutable summary = CompilerExecutableContext
          (SourceExecutableVersion (MemoValidity (ms_hs_hash summary) (unfoldingPolicyFor summary)
            (homeDependencyWitnesses summary) (incarnationFor summary)
            (exactImportEnvironment summary) Map.empty))
          (Set.fromList
            ([mkModule (moduleUnit (ms_mod summary)) name
              | HomeDependency name _ <- Map.keys (homeDependencyWitnesses summary)]
             ++ [mkModule (stringToUnit unit) (mkModuleName name)
                | (unit,name) <- Map.keys (exactImportEnvironment summary)]))
        originalExecutables = Map.fromList
          [(owner,CompilerExecutableContext (OriginalExecutableVersion digest localIncarnation)
            (Set.fromList [mkModule (stringToUnit unit) (mkModuleName name)
              | (unit,name) <- nubOrd (exactRequirements artifact
                  ++ fromMaybe [] (lookup key (scopeLexical scope)))]))
          | scope <- maybe [] pure (pvExactScope completedVariant)
          , artifact <- map (\(value,_,_) -> value) (scopeInterfaces scope) ++ scopeValueInterfaces scope
          , let key = (exactUnit artifact,exactModule artifact)
          , let owner = mkModule (stringToUnit (exactUnit artifact)) (mkModuleName (exactModule artifact))
          , Just digest <- [Map.lookup key exactIdentities]
          , let localIncarnation = if isJust (parseSessionModule (exactModule artifact)) then incarnation else Nothing]
        selectedExecutables = Map.union originalExecutables (Map.fromList
          [(ms_mod summary,sourceExecutable summary) | summary <- Map.elems summaryByDependency
            , ms_hsc_src summary == HsSrcFile])
    let interpreterState = cycleInterpreter cycleState
    selectedVersionsRef <- liftIO (newIORef Map.empty)
    executableObservationsRef <- liftIO $ if memoTrace
      then Just <$> newIORef Map.empty else pure Nothing
    -- 'null' forces only through the first refusal, preserving the selection
    -- predicate's short circuit. Rendering/full refusal enumeration is opt-in.
    let selectionRefusals :: ModSummary -> CompletedModuleVersion -> [MemoSelectionRefusal]
        selectionRefusals summary node =
          let entry = completedModuleEntry node
              validity = gmeValidity entry
          in [reason | (valid, reason) <-
               [(payloadOwner (gmePayload entry) == ms_mod summary, MemoSelectionOwner)
               ,(ms_mod summary `Set.notMember` unsealedClosure, MemoSelectionUnsealedClosure)
               ,(not (usesUnsealedSourceInputs unsealedInputs previous entry), MemoSelectionUnsealedUsage)
               ,(memoSourceHash validity == ms_hs_hash summary, MemoSelectionSourceHash)
               ,(memoUnfoldingPolicy validity == unfoldingPolicyFor summary, MemoSelectionUnfoldingPolicy)
               ,(memoHomeDependencies validity == homeDependencyWitnesses summary, MemoSelectionHomeDependencies)
               ,(sameExactEnvironment summary validity, MemoSelectionExactEnvironmentAndUsages)
               ,(not (isJust (parseSessionModule (moduleNameString (ms_mod_name summary))))
                   || (isJust incarnation && memoIncarnation validity == incarnation), MemoSelectionIncarnation)]
             , not valid]
    let depsValidSoFar modSum = liftIO $ do
          validMap <- readIORef validThisCycleRef
          pure (all (\d -> Map.findWithDefault False d validMap)
            (Set.toList (directHomeDeps modSum)))
        recordValidity modSum isValid =
          liftIO (modifyIORef' validThisCycleRef (Map.insert (ms_mod_name modSum) isValid))
        recordExecutableValidity modSum isValid =
          liftIO (modifyIORef' executableValidRef (Map.insert (ms_mod_name modSum) isValid))
        cachedInterface modSum entry
          | dropMemoInterface == Just (moduleNameString (ms_mod_name modSum)) = Nothing
          | otherwise = Just (finalizedHomeModInfo
              (loadedFinalized (payloadLoaded modSum (gmePayload entry))))
        interfaceReady _ modSum entry = isJust (cachedInterface modSum entry)
    -- Under TIDEPOOL_TIMING, name why a memoized module was recompiled.
    let memoMiss modSum reason = when timing $ liftIO $ compilerDiagnostic $
          "tidepool-memo-miss module=" ++ moduleNameString (ms_mod_name modSum)
            ++ " reason=" ++ reason
    -- Under TIDEPOOL_MEMO_TRACE, the same miss with the originating
    -- cycle and (when a prior entry exists) the exact per-dependency
    -- witness diff — added/removed/changed keys, each shown with old
    -- and new path/fingerprint separately so a path-only change is
    -- distinguishable from a real content change.
    let memoMissTrace modSum reason mEntry = liftIO $
          emitMemoMissTrace memoTrace requestIdentity
            (maybe "none" (show . gmeCycle) mEntry)
            (moduleNameString (ms_mod_name modSum))
            reason
            [ renderWitness d w | (d, w) <- Map.toList added ]
            [ renderWitness d w | (d, w) <- Map.toList removed ]
            [ renderWitnessChange d old new | (d, (old, new)) <- Map.toList changed ]
          where
            oldWitnesses = maybe Map.empty gmeDirectWitnesses mEntry
            newWitnesses = directWitnesses modSum
            added = Map.difference newWitnesses oldWitnesses
            removed = Map.difference oldWitnesses newWitnesses
            changed = Map.mapMaybe id $ Map.intersectionWith
              (\old new -> if old == new then Nothing else Just (old, new))
              oldWitnesses newWitnesses
            renderDependency (HomeDependency name kind) = moduleNameString name ++ "/" ++ show kind
            renderWitness d (HomeDependencyWitness witnessPath fp) =
              renderDependency d ++ ":path=" ++ maybe "<none>" id witnessPath ++ ",fingerprint=" ++ show fp
            renderWitnessChange d (HomeDependencyWitness op ofp) (HomeDependencyWitness np nfp) =
              renderDependency d
                ++ ":path=" ++ maybe "<none>" id op ++ "->" ++ maybe "<none>" id np
                ++ ",fingerprint=" ++ show ofp ++ "->" ++ show nfp
                ++ ",path_changed=" ++ show (op /= np)
                ++ ",fingerprint_changed=" ++ show (ofp /= nfp)
    let lookupValidMemo modSum
          | ms_mod modSum == targetOwner = pure Nothing
          | otherwise = do
              loaded <- liftIO (readIORef loadedModulesRef)
              if ms_mod modSum `Map.member` loaded
                then pure Nothing
                else lookupMemo memoRef modSum
        lookupMemo ref modSum = do
            depsOk <- depsValidSoFar modSum
            -- Cpp/TemplateHaskell gate here, before any entry lookup:
            -- unconditional. A 'QuasiQuotes'-only module may be memoizable
            -- when its previous parse proved that it contains no quotations.
            if ms_mod modSum `Set.member` unsealedClosure
              then memoMiss modSum "unsealed-input" >> pure Nothing
              else if not depsOk || hasUnconditionallyUntrackedCompileTimeExecution (ms_hspp_opts modSum)
              then do
                -- Only the deps this cycle actually marked invalid —
                -- not every direct dependency, which the always-on
                -- 'memoMiss' summary line above lists in full.
                invalidDeps <- if depsOk then pure [] else liftIO $ do
                  validMap <- readIORef validThisCycleRef
                  pure [ moduleNameString d
                       | d <- Set.toList (directHomeDeps modSum)
                       , not (Map.findWithDefault False d validMap) ]
                let traceReason
                      | not depsOk = "dependency-miss:" ++ unwords invalidDeps
                      | otherwise = "no-reuse:" ++ maybe "untracked-compile-time-execution"
                          ("extension=" ++) (untrackedExtensionName (ms_hspp_opts modSum))
                memoMiss modSum (if depsOk then "untracked-compile-time-execution" else "dependency-miss:" ++ unwords
                  [ moduleNameString d | d <- Set.toList (directHomeDeps modSum) ])
                memoMissTrace modSum traceReason Nothing
                pure Nothing
              else do
                m <- liftIO (readIORef ref)
                case Map.lookup (ms_mod_name modSum) m of
                  Nothing -> do
                    memoMiss modSum "absent"
                    memoMissTrace modSum "absent" Nothing
                    pure Nothing
                  Just entry -> do
                    let validity = gmeValidity entry
                        sameHash = memoSourceHash validity == ms_hs_hash modSum
                        sameOwner = payloadOwner (gmePayload entry) == ms_mod modSum
                        sameUnfoldingPolicy = memoUnfoldingPolicy validity == unfoldingPolicyFor modSum
                        sameHomeDependencies =
                          memoHomeDependencies validity == homeDependencyWitnesses modSum
                        sameExact = sameExactEnvironment modSum validity
                        -- Session generations are incarnation-local,
                        -- even within a multi-operation transaction.
                        -- Reuse requires both sides to name that owner.
                        -- Every
                        -- non-session module is exempt: its identity
                        -- is not incarnation-scoped.
                        sameIncarnation =
                          not (isJust (parseSessionModule (moduleNameString (ms_mod_name modSum))))
                            || (isJust incarnation && memoIncarnation validity == incarnation)
                        -- Unconditional compile-time execution was excluded
                        -- above. Only a recorded absence of quotations permits
                        -- reuse; equal source bytes preserve that parser fact.
                        compileTimeExecutionTracked =
                          moduleFactQuasiQuoteUse (payloadFacts (gmePayload entry)) == NoQuasiQuotes
                    -- Source hashes do not cover compile-time external inputs.
                    if not (moduleFactHasDependentFiles (payloadFacts (gmePayload entry)))
                        && compileTimeExecutionTracked
                        && sameHash
                        && sameOwner
                        && sameUnfoldingPolicy
                        && sameHomeDependencies
                        && sameExact
                        && sameIncarnation
                      then pure (Just entry)
                      else if not compileTimeExecutionTracked
                        then do
                          memoMiss modSum "untracked-compile-time-execution"
                          memoMissTrace modSum
                            ("no-reuse:untracked-compile-time-execution quasiquotes="
                              ++ renderQuasiQuoteUse (moduleFactQuasiQuoteUse (payloadFacts (gmePayload entry))))
                            (Just entry)
                          pure Nothing
                        else do
                          memoMiss modSum $ unwords
                            [ "dependent-files=" ++ show (moduleFactHasDependentFiles (payloadFacts (gmePayload entry)))
                            , "same-hash=" ++ show sameHash
                            , "same-owner=" ++ show sameOwner
                            , "same-unfolding-policy=" ++ show sameUnfoldingPolicy
                            , "same-home-dependencies=" ++ show sameHomeDependencies
                            , "same-exact-environment=" ++ show sameExact
                            , "same-incarnation=" ++ show sameIncarnation
                            , "quasiquotes=" ++ renderQuasiQuoteUse (moduleFactQuasiQuoteUse (payloadFacts (gmePayload entry))) ]
                          memoMissTrace modSum (unwords
                            [ "dependent-files=" ++ show (moduleFactHasDependentFiles (payloadFacts (gmePayload entry)))
                            , "same-hash=" ++ show sameHash
                            , "same-owner=" ++ show sameOwner
                            , "same-unfolding-policy=" ++ show sameUnfoldingPolicy
                            , "same-home-dependencies=" ++ show sameHomeDependencies
                            , "same-exact-environment=" ++ show sameExact
                            , "same-incarnation=" ++ show sameIncarnation
                            , "quasiquotes=" ++ renderQuasiQuoteUse (moduleFactQuasiQuoteUse (payloadFacts (gmePayload entry))) ]) (Just entry)
                          pure Nothing
    let sourceOrder = [summary
          | ModuleNode _ summary <- flattenSCCs (topSortModuleGraph True modGraphRaw Nothing)
          , ms_hsc_src summary == HsSrcFile]
    worldSources <- timeDetailPhase timing "ghc_setup" "world_source_selection" $ forM (pvWorldSources completedVariant) $ \(WorldSourceInputBasis {wsibSourceHeaders=headers,wsibFacts=facts,wsibAccumulated=privateInputs,wsibImports=imports,wsibPrefix=prefixImports}) -> do
      when (isJust (pvExactScope completedVariant)) (liftIO (throwIO WorldCellCorrupt))
      withHeldWorldSourceRefusal $
        captureHeldWorldSourceSelection headers (not sourceReuseDisabled) facts privateInputs imports prefixImports
          (matchedImportDriver matchedImports0) sourceObservation
    sourceSelection <- timeDetailPhase timing "ghc_setup" "exact_source_selection" $ case pvExactScope completedVariant of
      Nothing -> pure Nothing
      Just scope -> withSourceSelectionRefusal
        (selectCurrentSourceOriginals scope
          matchedImports0 (pvGeneratedScaffold completedVariant) modGraphRaw)
    let matchedImports = case matchedImports0 of
          MatchedImportDriver scoped driver choices _ ->
            MatchedImportDriver scoped driver choices sourceSelection
    selectedExact <- traverse (either (liftIO . fail) pure . extendSourceSelectedOriginals sourceSelection)
      (pvExactScope completedVariant)
    let canonicalOriginalInputs = case worldSources of
          Just (WorldSourceSelection _ _ _ _ inputs) -> inputs
          Nothing -> Nothing
        canonicalOriginalFor summary
          | ms_hsc_src summary == HsSrcFile = canonicalOriginalInputs >>=
              (\inputs -> lookupCanonicalOriginalInput inputs (ms_mod summary))
          | otherwise = Nothing
    nativeUseLogger <- liftIO (readLogger "tidepool.compiler.native_uses")
    let nativeReference owner = do
          WorldSourceInputBasis {wsibFacts=facts} <- pvWorldSources completedVariant
          worldOriginalReferenceFor facts owner
        nativeCanonical summary = isJust (canonicalOriginalFor summary)
          && isJust (nativeReference (ms_mod summary))
        nativeOriginalInputs = Map.fromListWith Set.union $
          [(ms_mod summary,Set.singleton reference) | summary <- sourceOrder
            , isJust (canonicalOriginalFor summary)
            , reference <- maybe [] pure (nativeReference (ms_mod summary))]
          ++ [(mi_module iface,Set.singleton reference)
             | WorldSourceInputBasis {wsibImports=imports} <- maybe [] pure (pvWorldSources completedVariant)
             , entry <- worldImportEntries imports
             , let iface = worldTypeEntryInterface entry
             , reference <- maybe [] pure (nativeReference (mi_module iface))]
        referencesForName name = maybe Set.empty
          (\owner -> Map.findWithDefault Set.empty owner nativeOriginalInputs) (nameModule_maybe name)
        uniqueReference name references = case Set.toAscList references of
          [] -> pure Nothing
          [reference] -> pure (Just reference)
          _ -> throwIO (OriginalNativeNameConflict name)
        referenceForName name = do
          -- Original association follows the defining Name. A facade export
          -- cannot substitute its own Original for a package-backed name;
          -- absent defining custody leaves the symbol on the package path.
          uniqueReference name (referencesForName name)
        -- Observe actual Names on both compilation routes and warm reuse.
        -- This is a bounded census, not an acquisition: even conflicting or
        -- subsequently dead uses must not change admission while tracing.
        traceNativeUses phase owner bindings = when (loggerEnabled nativeUseLogger LogDebug) $ do
          let pairs (NonRec identifier value) = [(identifier,value)]
              pairs (Rec values) = values
              definitions = concatMap pairs bindings
              tops = Set.fromList (map (idName . fst) definitions)
              identifiers = Map.fromList
                [(idName identifier,identifier)
                | identifier <- map fst definitions ++ freeIdsOfBinds bindings]
              ownerKey = unitString (moduleUnit owner) ++ ":" ++ moduleNameString (moduleName owner)
          logEvent nativeUseLogger LogDebug "native_uses.census"
            [("phase",LogText phase),("owner",LogText ownerKey)
            ,("identifier_count",LogInteger (fromIntegral (Map.size identifiers)))
            ,("identifiers_omitted",LogInteger (fromIntegral (max 0 (Map.size identifiers - 64))))
            ,("native_input_count",LogInteger (fromIntegral (sum (map Set.size (Map.elems nativeOriginalInputs)))))
            ,("native_input_sample",LogText (show (take 16
                [(unitString (moduleUnit inputOwner),moduleNameString (moduleName inputOwner),reference)
                | (inputOwner,references) <- Map.toAscList nativeOriginalInputs
                  , reference <- Set.toAscList references])))]
          when (loggerEnabled nativeUseLogger LogTrace) $ forM_ (take 64 (Map.toAscList identifiers)) $ \(name,identifier) -> do
            let references = Set.toAscList (referencesForName name)
                selectedSource = case (pvWorldSources completedVariant,nameModule_maybe name) of
                  (Just (WorldSourceInputBasis {wsibFacts=facts}),Just definingOwner) ->
                    worldHasSelectedSource facts
                      (unitString (moduleUnit definingOwner),moduleNameString (moduleName definingOwner))
                  _ -> False
            logTrace nativeUseLogger "native_uses.identifier"
              [("phase",LogText phase),("owner",LogText ownerKey)
              ,("identity",LogText (show (preparedRootIdentity identifier)))
              ,("name_unique",LogText (show (nameUnique name)))
              ,("defined_here",LogBool (Set.member name tops))
              ,("selected_source",LogBool selectedSource)
              ,("original_reference_count",LogInteger (fromIntegral (length references)))
              ,("original_references",LogText (show (take 2 references)))]
    let captureSourceDependenciesFor env guts = case pvDependencyBasis completedVariant of
          Nothing -> pure ()
          Just basis -> do
            identifiers <- preparedExecutableDependencies env (mg_binds guts) (freeIdsOfBinds (mg_binds guts))
            let isSource name = case (pvWorldSources completedVariant,nameModule_maybe name) of
                  (Just (WorldSourceInputBasis {wsibFacts=facts}),Just owner) ->
                    worldHasSelectedSource facts (unitString (moduleUnit owner),moduleNameString (moduleName owner))
                  _ -> False
            uses <- fmap catMaybes $ forM identifiers $ \identifier ->
              if isSource (idName identifier) && isNothing (isDataConId_maybe identifier) then do
                reference <- referenceForName (idName identifier)
                pure ((\selected -> (preparedRootIdentity identifier,selected)) <$> reference)
              else pure Nothing
            let previous = case pvWorldCompletedDependencies completedVariant of
                  Nothing -> Map.empty
                  Just (WorldPrivateCompletion _ _ _ outputs _ _) -> outputs
                inherited = concat
                  [finalizedSourceUses selected | identifier <- identifiers
                    , Just selected <- [Map.lookup (idName identifier) previous]]
            captureSourceDependencies basis (uses ++ inherited)
    let (freshGraph, exactImports) = case worldSources of
          Nothing -> sourceEvidenceGraph selectedExact modGraphRaw
          Just (WorldSourceSelection (WorldSourceBasis _ selected) imports _ _ _) ->
            let owners = Set.fromList [key | value <- maybe [] pure selected,(key,_,_,_) <- selectedOriginalRows value]
                -- Strip the same exact imports this completion recorded,
                -- including source-less carried interfaces. Their absence
                -- from source lookup is not a package-resolution witness.
                exactOwners = Map.fromList [(mkModuleName name,unit)
                  | (_,edges) <- imports,(_,name,_,unit) <- edges]
                operandOwners = Map.fromList
                  [(mkModuleName (exactModule artifact),exactUnit artifact)
                    | operand <- maybe [] pure (pvWorldOperand completedVariant)
                    , let artifact = worldCellOperandInterface operand]
                (ordinary,_) = sourceEvidenceGraphFor (Map.union operandOwners exactOwners) exactOwners modGraphRaw
                fresh (ModuleNode _ summary) =
                  (unitString (moduleUnit (ms_mod summary)),moduleNameString (ms_mod_name summary)) `Set.notMember` owners
                fresh _ = True
            in (if Set.null owners then ordinary else mkModuleGraph (filter fresh (mgModSummaries' ordinary)),imports)
        -- Compiled selected-source qualification belongs to its own receipt.
        -- Fresh completion evidence cannot replace an admitted exact owner.
        sourceCaptureGraph = if isJust worldSources then freshGraph else modGraphRaw
    let home = moduleUnit targetOwner
        homeNodes = Set.fromList [ms_mod_name summary | ModuleNode _ summary <- mgModSummaries' freshGraph
          , moduleUnit (ms_mod summary) == home]
        homeQualifier NoPkgQual = True
        homeQualifier (ThisPkg unit) = unitString unit == unitString home
        homeQualifier _ = False
        freshHome = [(renderDependencyQualifier (dependencyQualifier qualifier),moduleNameString (unLoc name),boot,unitString home)
          | ModuleNode _ summary <- mgModSummaries' freshGraph
          , ms_mod summary == targetOwner, ms_hsc_src summary /= HsBootFile
          , (boot,imports) <- [(False,ms_textual_imps summary),(True,ms_srcimps summary)]
          , (qualifier,name) <- imports, homeQualifier qualifier, unLoc name `Set.member` homeNodes]
        exactHome = [(renderDependencyQualifier qualifier,name,boot,unit)
          | ((unit',name',False),edges) <- exactImports
          , (unit',name') == (unitString home,moduleNameString (moduleName targetOwner))
          , (qualifier,name,boot,unit) <- edges]
        completeActualImports = do
          frontend <- atomicModifyIORef' targetImportFrontendRef (\held -> (Nothing,held)) >>= maybe
            (fail "import completion lacks its successful current root frontend") pure
          completed <- completeImportAdmission frontend (freshHome ++ exactHome)
          case completed of
            CompletedFiniteImports finite -> pure (Just (ExactCompilation finite exactImports))
            CompletedWorldImports worldCompletion@(CompletedWorldImportAdmission identity actualAttempt _) -> do
              case (pvWorldSources completedVariant,actualAttempt) of
                (Just (WorldSourceInputBasis {wsibFacts=facts,wsibReceipt=receipt}),ImportAttempt actualRequest actualIncarnation actualRoot _ _)
                  | completedWorldInputsIdentity identity == worldInputsIdentityBytes facts
                  , completedWorldCompilerIdentity identity == worldInputsCompilerIdentityBytes facts
                  , completedWorldBindingScope identity == worldInputsBindingScope facts
                  , actualRequest == requestIdentity, actualIncarnation == incarnation, actualRoot == targetOwner ->
                    writeIORef receipt ((\selected -> (selected,worldCompletion)) <$> worldSources)
                _ -> throwIO WorldCellCorrupt
              pure Nothing
            CompletedOrdinaryImports _ -> pure Nothing
    when (any (\(_, imports) -> any (\(_, _, boot, _) -> boot) imports) exactImports) $
      liftIO $ ioError $ userError "exact scope does not admit SOURCE boot imports"
    let sourceFreeOwners = Set.fromList (pvDownsweepExcludes completedVariant
          ++ [mkModuleName (exactModule iface)
             | scope <- maybe [] pure (pvExactScope completedVariant)
             , iface <- scopeValueInterfaces scope])
    normalCandidates <- timeDetailPhase timing "ghc_setup" "candidate_admission" $ case candidateManifest of
      Nothing -> pure Map.empty
      Just manifest -> certifyModuleCandidates interfaceViews requestIdentity (forkExactContextWithPackageFacts packageFinder)
        (compilerProducerFor completedVariant) selectedExact
        sourceFreeOwners capturedCandidates manifest modGraphRaw targetName
    let acceptedCandidates = if sourceReuseDisabled then Map.empty else normalCandidates
        exactCanonicalInterfaces = maybe Map.empty scopeCanonicalInterfaces selectedExact
        candidateCanonicalInterfaces = Map.fromList
          [((candidateUnit original,candidateModule original),
              ModuleInterfaceAdmission (admittedCandidateProof admitted))
            | admitted <- Map.elems acceptedCandidates
            , let original = admittedCandidateOriginal admitted]
        worldCanonicalInterfaces = case worldSources of
          Nothing -> Map.empty
          Just (WorldSourceSelection _ _ _ selected _) -> selected
        -- Every admission remains paired with its actual issuer. Map precedence
        -- cannot select between independently admitted proofs of the same owner.
        duplicateCanonicalOwners = Set.toAscList (Set.unions
          [ Map.keysSet (Map.intersection exactCanonicalInterfaces candidateCanonicalInterfaces)
          , Map.keysSet (Map.intersection exactCanonicalInterfaces worldCanonicalInterfaces)
          , Map.keysSet (Map.intersection candidateCanonicalInterfaces worldCanonicalInterfaces)
          ])
        selectedCanonicalInterfaces = Map.unions
          [exactCanonicalInterfaces,candidateCanonicalInterfaces,worldCanonicalInterfaces]
    unless (null duplicateCanonicalOwners) $ liftIO $ fail
      ("canonical interface admissions duplicate an owner: " ++ show duplicateCanonicalOwners)
    let hostBindingOriginAdmissions = do
          selectedTypes <- pvHostBindingTypeInputs completedVariant (pvWorldSources completedVariant)
          foldM retainOrigin selectedCanonicalInterfaces selectedTypes
        retainOrigin admitted entry = do
          origin <- either fail pure (worldTypeCanonicalInterfaceAdmission entry)
          case origin of
            Nothing -> pure admitted
            Just proof -> do
              let artifact = worldTypeEntryArtifact entry
                  owner = (exactUnit artifact,exactModule artifact)
              forM_ (Map.lookup owner admitted) $ \previous -> unless (sameOrigin previous proof)
                (fail "selected host origin has competing canonical admissions")
              pure (Map.insert owner proof admitted)
        sameOrigin (ModuleInterfaceAdmission previous) (ModuleInterfaceAdmission current) =
          normalizeInterfaceEvidence (ModuleInterfaceEvidence previous)
            == normalizeInterfaceEvidence (ModuleInterfaceEvidence current)
        sameOrigin previous current = previous == current
    -- Captured source admission precedes ordinary acceleration. Retained World
    -- owners take precedence even when their current ingress does not match;
    -- private aliases and generated/session targets cannot borrow startup facts.
    let capturedOwners = case worldSources of
          Nothing -> Set.empty
          Just _ -> Set.fromList
            [ms_mod summary | summary <- sourceOrder
            , ms_mod summary /= targetOwner
            , not (isReservedSessionModuleName (moduleNameString (ms_mod_name summary)))
            , Just physical <- [normalise <$> ml_hs_file (ms_location summary)]
            , capturedSource completedVariant physical
            , ms_mod_name summary `Map.notMember` normalCandidates
            , isNothing (canonicalOriginalFor summary)]
        fallbackVersions = Map.withoutKeys
          (Map.restrictKeys (cycleFallbackSourceVersions cycleState) capturedOwners)
          (Map.keysSet (cycleSourceVersions cycleState))
        fallbackOwners = Map.keysSet fallbackVersions
        versions = Map.union (cycleSourceVersions cycleState) fallbackVersions
    liftIO $ emitCount timing "world.startup_candidates.available" (fromIntegral (Map.size fallbackVersions))
    liftIO $ do
      let select summary = do
            byIngress <- Map.lookup (ms_mod summary) versions
            let ingress = MemoSelectionKey (ms_hs_hash summary) (unfoldingPolicyFor summary)
                  (homeDependencyWitnesses summary) (incarnationFor summary)
                  (exactImportEnvironment summary)
            narrowed <- Map.lookup ingress byIngress
            find (null . selectionRefusals summary) (Map.elems narrowed)
          selected = Map.fromList [(ms_mod summary,node)
            | summary <- Map.elems summaryByDependency, ms_mod summary /= targetOwner
            , Just node <- [select summary]]
      writeIORef selectedVersionsRef selected
      writeIORef memoRef (Map.fromList
        [(moduleName owner,completedModuleEntry node) | (owner,node) <- Map.toList selected])
    -- One dependency-order decision combines current admitted originals with
    -- source memo validation. An offered name or a previous HPT entry cannot
    -- substitute for this cycle's accepted candidate proof.
    validatedMemo <- timeDetailPhase timing "ghc_setup" "memo_validation_hpt_restore" $ do
        retainedEntries <- fmap catMaybes $ forM sourceOrder $ \summary ->
          case Map.lookup (ms_mod_name summary) normalCandidates of
            Just _ -> recordValidity summary True >> pure Nothing
            Nothing | isJust (canonicalOriginalFor summary) ->
              recordValidity summary True >> pure Nothing
            Nothing -> do
              cached <- lookupValidMemo summary
              let ready = cached >>= \entry -> case cachedInterface summary entry of
                    Nothing -> Nothing
                    Just _ -> Just entry
              recordValidity summary (isJust ready)
              pure ((\entry -> (ms_mod summary,entry)) <$> ready)
        liftIO (writeIORef validThisCycleRef Map.empty)
        current <- getSession
        selectedVersions <- liftIO (readIORef selectedVersionsRef)
        let normalEntries = Map.fromList retainedEntries
            validEntries = if sourceReuseDisabled then Map.empty else normalEntries
            restoredHomes = [if backendGeneratesCode (backend (ms_hspp_opts summary))
                  then hmi else hmi {hm_linkable=emptyHomeModInfoLinkable}
              | summary <- sourceOrder
              , let owner = ms_mod summary
              , Just entry <- [Map.lookup owner validEntries]
              , Just node <- [Map.lookup owner selectedVersions]
              , let hmi = completedModuleHome node
              , isNothing (lookupHpt (hsc_HPT current) (ms_mod_name summary))
              , let finalized = hm_iface (finalizedHomeModInfo (loadedFinalized
                      (payloadLoaded summary (gmePayload entry))))
              , mi_module finalized == owner
              , mi_iface_hash (mi_final_exts (hm_iface hmi)) == mi_iface_hash (mi_final_exts finalized)]
        when sourceReuseDisabled $ liftIO $ do
          writeIORef disabledSourceOwnersRef (Set.union (Map.keysSet normalEntries)
            (Set.fromList [ms_mod summary | summary <- sourceOrder
              , ms_mod_name summary `Map.member` normalCandidates]))
          writeIORef memoRef Map.empty
        setSession (hscUpdateHPT (\table -> foldr
          (\hmi homes -> addToHpt homes (moduleName (mi_module (hm_iface hmi))) hmi)
          table restoredHomes) current)
        pure validEntries
    liftIO $ do
      selected <- readIORef selectedVersionsRef
      let matched = Map.restrictKeys selected fallbackOwners
          reused = Map.restrictKeys validatedMemo fallbackOwners
      emitCount timing "world.startup_candidates.selected" (fromIntegral (Map.size matched))
      emitCount timing "world.startup_candidates.selection_refused"
        (fromIntegral (Map.size fallbackVersions - Map.size matched))
      emitCount timing "world.startup_candidates.frontend_reused" (fromIntegral (Map.size reused))
      emitCount timing "world.startup_candidates.frontend_refused"
        (fromIntegral (Map.size matched - Map.size reused))
    disabledSourceOwners <- liftIO (readIORef disabledSourceOwnersRef)
    forM_ sourceOrder $ \summary -> liftIO $ do
      let retainedVersion = ms_mod summary `Map.member` validatedMemo
          canonicalVersion = ms_mod_name summary `Map.member` acceptedCandidates
            || isJust (canonicalOriginalFor summary)
          reusable = retainedVersion || canonicalVersion
          disabled = ms_mod summary `Set.member` disabledSourceOwners
          decision | disabled = ReuseDisabled
                   | reusable = ReuseHit
                   | otherwise = ReuseMiss
          reason | disabled = CacheDisabled
                 | reusable = Matched
                 | ms_mod summary `Set.member` unsealedClosure = ChangedDependency
                 | hasUnconditionallyUntrackedCompileTimeExecution (ms_hspp_opts summary) = ThFresh
                 | otherwise = case Map.lookup (ms_mod summary) versions of
                     Nothing -> Absent
                     Just previous ->
                       if any ((== ms_hs_hash summary) . memoSourceHash)
                           [validity | entries <- Map.elems previous, validity <- Map.keys entries]
                         then ChangedDependency else ChangedSource
      reuseEvent SourceFrontend decision reason summary
      when disabled $ do
        reuseEvent FinalizedCore ReuseDisabled CacheDisabled summary
        reuseEvent Interface ReuseDisabled CacheDisabled summary
      when reusable $ do
        reuseEvent FinalizedCore ReuseHit Matched summary
        reuseEvent Interface ReuseHit Matched summary
    timeDetailPhase timing "ghc_setup" "recovery_activation" $ liftIO $ do
      selectedVersions <- readIORef selectedVersionsRef
      recovery <- cycleActivateRecovery cycleState (Map.restrictKeys selectedVersions (Map.keysSet validatedMemo))
      writeIORef completionRecoveryRef (Just recovery)
    let recompiledOwners = Set.fromList [ms_mod summary | summary <- sourceOrder
          , ms_mod summary `Map.notMember` validatedMemo
          , ms_mod_name summary `Map.notMember` acceptedCandidates
          , isNothing (canonicalOriginalFor summary)]
        freshSource summary = ms_hsc_src summary == HsSrcFile
          && ms_mod summary `Set.member` recompiledOwners
          && isNothing (canonicalOriginalFor summary)
        sourceFlags = Map.fromList [(ms_mod summary, ms_hspp_opts summary) | summary <- sourceOrder]
        forceFreshSource summary
          | freshSource summary = summary
              {ms_hspp_opts=gopt_set (ms_hspp_opts summary) Opt_ForceRecomp}
          | otherwise = summary
        restoreFreshSource summary
          | freshSource summary
          , Just original <- Map.lookup (ms_mod summary) sourceFlags
          , not (gopt Opt_ForceRecomp original) = summary
              {ms_hspp_opts=gopt_unset (ms_hspp_opts summary) Opt_ForceRecomp}
          | otherwise = summary
    interpreterResources <- beginResourceTiming timing
    beforeEpoch <- liftIO (compilerInterpreterEpoch <$> readIORef interpreterState)
    when usesInterpreter $ do
      liftIO markInterpreterMutation
      getSession >>= liftIO . activateCompilerInterpreter interpreterState selectedExecutables recompiledOwners
      liftIO (writeIORef interpreterAttempt InterpreterConfirmed)
    epoch <- liftIO (compilerInterpreterEpoch <$> readIORef interpreterState)
    when (epoch /= beforeEpoch) $ do
      liftIO (emitReuse timing reuseContext NativeImage ReuseEpochRotated Epoch Nothing 1 Nothing)
      current <- getSession
      setSession (hscUpdateHPT (\table -> foldr
        (\home homes -> addToHpt homes (moduleName (mi_module (hm_iface home))) (withoutBytecode home))
        emptyHomePackageTable (eltsHpt table)) current)
    endResourceTiming interpreterResources "ghc_setup" "interpreter_activation"
    timeDetailPhase timing "ghc_setup" "memo_executable_hpt_restore" $ do
      let cache = cycleInterfaceCache cycleState
      selectedVersions <- liftIO (readIORef selectedVersionsRef)
      forM_ sourceOrder $ \summary -> forM_ (Map.lookup (ms_mod summary) validatedMemo) $ \entry -> do
        current <- getSession
        original <- liftIO (requireCompletedModuleHome (hsc_HPT current) entry)
        let finalized = payloadFinalized (gmePayload entry)
            nodeEpoch = completedModuleEpoch <$> Map.lookup (ms_mod summary) selectedVersions
            sameEpoch = nodeEpoch == Just epoch
            home = if sameEpoch then original else withoutBytecode original
            hasCode = isJust (homeMod_bytecode (hm_linkable home))
              || isJust (homeMod_object (hm_linkable home))
            needsBytecode = backendGeneratesCode (backend (ms_hspp_opts summary))
              && (not sameEpoch || not hasCode)
        -- Observe the actual capacity branch separately from source validity.
        forM_ executableObservationsRef $ \observations -> liftIO $
          modifyIORef' observations (Map.insert (ms_mod summary)
            (MemoExecutableTrace nodeEpoch epoch hasCode needsBytecode))
        when (ms_mod summary `Set.member` fallbackOwners) $ liftIO $
          emitCount timing (if needsBytecode then "world.startup_candidates.executable_regenerated"
            else "world.startup_candidates.executable_preserved") 1
        refreshed <- if needsBytecode
          then do
            -- Executable demand can follow metadata-only preparation in the
            -- same epoch. A retired epoch also needs new RemotePtrs. Both
            -- consume the retained finalized Core and publish its complete
            -- current interface/linkable pair without a source frontend.
            let native = scopeRetainedSummaryHscEnv summary current
                guts = (finalizedTidyGuts finalized) {cg_modBreaks=Nothing}
            liftIO markInterpreterMutation
            bytecode <- timePhase timing "retained_source_bytecode" (liftIO
              (generateFreshByteCode native (ms_mod_name summary) (mkCgInteractiveGuts guts) (ms_location summary)))
            pure home {hm_linkable=justBytecode bytecode}
          else pure home
        -- A same-epoch hit without new bytecode already has this exact HMI.
        when (needsBytecode || not sameEpoch) $
          setSession (hscUpdateHPT (\table -> addToHpt table (ms_mod_name summary) refreshed) current)
        -- Make publishes empty linkables for metadata-only loads. This
        -- selected complete owner retains the exact current executable
        -- capacity, including across code-to-metadata-to-code transitions.
        liftIO (addHmiToCache cache refreshed)
    -- Observe the original ingress, not the already-pruned working memo.
    -- Failed checks inspect only versions under this exact immutable key.
    when memoTrace $ liftIO $ do
      observedSelections <- readIORef selectedVersionsRef
      observedExecutables <- maybe (pure Map.empty) readIORef executableObservationsRef
      forM_ (Map.toList summaryByDependency) $ \(dependency@(HomeDependency name kind), summary) -> do
        let HomeDependencyWitness selectedPath fingerprint = summaryFingerprints Map.! dependency
            resolvedPath = normalise <$> ml_hs_file (ms_location summary)
            directDeps = [moduleNameString d | d <- Set.toList (directHomeDeps summary)]
            digestHex = case Map.lookup dependency dependencyDigests of
              Just (HomeDependencyDigest bytes) -> hexBytes bytes
              Nothing -> "<none>"
            keyFacts = show (ms_hs_hash summary, unfoldingPolicyFor summary,
              [(moduleNameString child, show sourceKind, hexBytes bytes)
                | (HomeDependency child sourceKind, HomeDependencyDigest bytes) <-
                    Map.toAscList (homeDependencyWitnesses summary)],
              incarnationFor summary,
              [(owner, hexBytes bytes) | (owner, HomeDependencyDigest bytes) <-
                  Map.toAscList (exactImportEnvironment summary)])
            keySha = hexBytes (SHA256.hash (TextEncoding.encodeUtf8 (Text.pack keyFacts)))
            observation state narrowed originating failures omitted = MemoSelectionTrace
              state (unitString (moduleUnit (ms_mod summary))) keySha narrowed originating failures omitted
                (Map.lookup (ms_mod summary) observedExecutables)
            selection
              | ms_mod summary == targetOwner = observation MemoTargetExcluded 0 Nothing [] 0
              | otherwise = case Map.lookup (ms_mod summary) versions of
                    Nothing -> observation MemoOwnerAbsent 0 Nothing [] 0
                    Just byIngress ->
                      let ingress = MemoSelectionKey (ms_hs_hash summary) (unfoldingPolicyFor summary)
                            (homeDependencyWitnesses summary) (incarnationFor summary)
                            (exactImportEnvironment summary)
                      in case Map.lookup ingress byIngress of
                        Nothing -> observation MemoIngressAbsent 0 Nothing [] 0
                        Just narrowed ->
                          let checked = [(node, map memoSelectionRefusalName (selectionRefusals summary node))
                                | node <- Map.elems narrowed]
                              selected = Map.lookup (ms_mod summary) observedSelections
                              rejected = [(gmeCycle (completedModuleEntry node), checks)
                                | (node, checks) <- checked, not (null checks)]
                          in observation (if isJust selected then MemoSelected else MemoMatchingRejected)
                            (Map.size narrowed) (gmeCycle . completedModuleEntry <$> selected)
                            (take 16 rejected) (max 0 (length rejected - 16))
        emitMemoCycleGraph memoTrace requestIdentity (moduleNameString name) (show kind)
          selectedPath resolvedPath fingerprint directDeps digestHex selection
    let bodyTier = nativeBodyTier (pvPurpose completedVariant)
    -- Setup includes target/source admission, graph and dependency selection,
    -- memo validation, recovery cache selection and executable HPT restoration.
    -- Child resource rows attribute work where it is consumed; lazy compiler
    -- facts are not forced for measurement. This flat phase ends before load'.
    setupT1 <- monotonicTime
    endResourceTiming setupResources "compile" "ghc_setup"
    liftIO (emitPhase timing "ghc_setup" (elapsedMs sessionT0 setupT1))
    observedPlan <- pvPlan completedVariant observedWorldSources interfaceViews timing targetName sourceObservation modGraphRaw selectedExact matchedImports
    -- Returned environments outlive this request's observer, just as the
    -- resident session does. Keep all plan-owned hooks, restoring only ours.
    let originalPlan = observedPlan
        finalResultEnvironment environment =
          let final = finalizeCycleResultEnvironment observedPlan environment
          in final {hsc_hooks=(hsc_hooks final) {runMetaHook=originalMetaHook}}
    certifiedEnv <- getSession
    let acceptedNames = Map.keysSet acceptedCandidates
        loadRequired = any ((== CandidateLoadForExecution) . admittedCandidateLoading)
          (Map.elems acceptedCandidates)
        candidateKeys = Set.fromList [mkNodeKey (ModuleNode [] (admittedCandidateSummary candidate))
          | candidate <- Map.elems acceptedCandidates]
        loadDependencies = sourceLoadDependencyGraph modGraphRaw
        canonicalInterfaceKeys = Set.fromList
          [mkNodeKey node | node@(ModuleNode _ summary) <- mgModSummaries' (pepLoadGraph originalPlan)
            , isJust (canonicalOriginalFor summary)
            , not (backendGeneratesCode (backend (ms_hspp_opts summary)))]
        candidateDeferred = reverseDependencyClosure loadDependencies
          ((if loadRequired then Set.empty else candidateKeys) `Set.union` canonicalInterfaceKeys)
        -- SOURCE importers, including transitive users of their types, need
        -- Make to tie their details against the current ordinary homes. Keep
        -- affected dependents and their dependencies in the existing plan.
        bootKeys = Set.fromList [mkNodeKey node
          | node@(ModuleNode _ summary) <- mgModSummaries' (pepLoadGraph originalPlan)
          , ms_hsc_src summary == HsBootFile]
        sourceDependents = reverseDependencyClosure loadDependencies bootKeys
        sourceLoadKeys = dependencyClosure loadDependencies
          (candidateDeferred `Set.intersection` sourceDependents)
        deferred = candidateDeferred `Set.difference` sourceLoadKeys
        candidateLoadGraph = mkModuleGraph
          [node | node <- mgModSummaries' (pepLoadGraph originalPlan)
            , mkNodeKey node `Set.notMember` deferred]
        plan = originalPlan {pepLoadGraph=candidateLoadGraph}
        installCandidatePhaseHomes authority = unless (Set.null acceptedNames) $ do
          current <- getSession
          -- Exact hydration owns the lexical graph; installing
          -- source-selected candidates preserve that authority.
          when (isNothing (pvExactScope completedVariant)) $
            setSession current { hsc_mod_graph = modGraphRaw }
          forM_ (Set.toAscList acceptedNames) $ \name ->
            case lookupHpt (hsc_HPT certifiedEnv) name of
              Nothing -> liftIO $ ioError $ userError
                "certified candidate disappeared before HPT installation"
              Just hmi -> do
                forM_ (Map.lookup name acceptedCandidates) $ \candidate ->
                  case admittedCandidateLoading candidate of
                    CandidateInterfaceOnly -> pure ()
                    CandidateLoadForExecution -> do
                      loaded <- getSession
                      case lookupHpt (hsc_HPT loaded) name of
                        Just executable
                          | mi_module (hm_iface executable) == mi_module (hm_iface hmi)
                          , let linkable = hm_linkable executable
                          , isJust (homeMod_bytecode linkable) || isJust (homeMod_object linkable) ->
                              pure ()
                        _ -> liftIO $ ioError $ userError
                          "source-selected native candidate lacks its current GHC executable"
                selected <- case Map.lookup name (phaModuleHomes authority) of
                  Just (PhaseInstalledOrdinaryHome current) -> do
                    unless (sameWorldCellHome current hmi) (liftIO (throwIO (CompletedModuleHomeMismatch (mi_module (hm_iface hmi)))))
                    pure current
                  Just (PhaseBootHome _) -> liftIO (throwIO (CompletedModuleHomeMismatch (mi_module (hm_iface hmi))))
                  _ -> pure hmi
                installPreparedInterface name selected
    liftIO (emitCount timing "candidate_executable_required"
      (toInteger (length [() | candidate <- Map.elems acceptedCandidates
        , admittedCandidateLoading candidate == CandidateLoadForExecution])))
    -- Restore the representation-affecting extraction flags before 'load''
    -- touches a home module. Its TH/QQ downgrade sets
    -- Opt_OmitInterfacePragmas, which disables automatic field unboxing, and
    -- leaves Opt_UnboxSmallStrictFields at -O0. A type graph can then intern
    -- the downgraded DataCon while executable STG from another program interns
    -- its canonical layout, giving one nominal constructor two physical
    -- declarations.
    --
    -- Keep the downgrade's interpreter backend and link settings intact:
    -- 'load'' needs those to provision splice bytecode. The bytecode choice is
    -- still session-wide in 'canonicalizeDFlags'
    -- (Opt_UseBytecodeRatherThanObjects).
    let plannedLoadGraph = pepLoadGraph plan
        privateTarget = isWorldCell completedVariant && isJust (capturedTarget >>= capturedResidentBody)
        -- GHC 9.12's LoadDependenciesOf also builds the root. An acyclic
        -- checked leaf is owned by the deferred frontend. A private entry
        -- must be such a leaf even before Make's graph was narrowed.
        leafNode graph = case
          [node | node@(ModuleNode _ ms) <- mgModSummaries' graph, ms_mod ms == targetOwner] of
            [node@(ModuleNode _ summary)]
              | ms_hsc_src summary == HsSrcFile
              , not (any (elem (mkNodeKey node) . nodeDependencies False) (mgModSummaries' graph)) ->
                  Just (mkNodeKey node)
            _ -> Nothing
        plannedLeaf = leafNode plannedLoadGraph
        (loadGraph, loadHowMuch) = case (preparation, privateTarget, plannedLeaf) of
          (PrepareStg, False, _) -> (plannedLoadGraph, LoadAllTargets)
          (_, _, Just key) -> (mkModuleGraph [node | node <- mgModSummaries' plannedLoadGraph
            , mkNodeKey node /= key], LoadAllTargets)
          (CheckOnly, _, Nothing)
            | any (\case
                ModuleNode _ ms -> ms_mod ms == targetOwner && ms_hsc_src ms == HsSrcFile
                _ -> False) (mgModSummaries' plannedLoadGraph) ->
                (plannedLoadGraph, LoadDependenciesOf (mkModule (toUnitId (moduleUnit targetOwner)) targetName))
          _ -> (plannedLoadGraph, LoadAllTargets)
    privateSummary <- if not privateTarget then pure Nothing else case
        [ms | ms <- pepSummaries plan, ms_mod ms == targetOwner] of
      [summary] | ms_hsc_src summary == HsSrcFile
        , closedWorldCellPurpose (pvPurpose completedVariant)
        -- Canonical interface selection can already have deferred the
        -- driver with its dependencies. Prove leaf ownership in the source
        -- graph and exclusion in the graph actually sent to Make.
        , Just key <- leafNode modGraphRaw
        , not (any (\node -> mkNodeKey node == key || key `elem` nodeDependencies False node)
            (mgModSummaries' loadGraph))
        , Map.notMember targetName acceptedCandidates, isNothing (canonicalOriginalFor summary) ->
            pure (Just summary)
      _ -> liftIO (throwIO WorldCellCorrupt)
    -- Only the closed final make graph needs disposable physical interfaces.
    -- Interface-only peers still need views when another candidate needs make.
    liftIO (emitCount timing "candidate_compiler_view_attempt" 0)
    liftIO (emitCount timing "candidate_compiler_view_complete" 0)
    let loadedCandidateOwners = Set.fromList
          [ms_mod summary | ModuleNode _ summary <- mgModSummaries' loadGraph
            , ms_hsc_src summary == HsSrcFile]
    candidateViews <- fmap Map.fromList $ forM
      [(index,candidate) | (index,(_,candidate)) <- zip [0..] (Map.toAscList acceptedCandidates)
        , ms_mod (admittedCandidateSummary candidate) `Set.member` loadedCandidateOwners] $ \(index,candidate) -> do
          let summary = admittedCandidateSummary candidate
              originalFlags = ms_hspp_opts summary
              canonicalSummary = summary {ms_hspp_opts =
                (canonicalizeDFlags originalFlags)
                  {backend = backend originalFlags, ghcLink = ghcLink originalFlags}}
          liftIO (emitCount timing "candidate_compiler_view_attempt" 1)
          view <- liftIO $ materializeCandidateCompilerView compilerViewDirectory
            index certifiedEnv (admittedCandidateProof candidate) canonicalSummary
          liftIO (emitCount timing "candidate_compiler_view_complete" 1)
          when (admittedCandidateLoading candidate == CandidateLoadForExecution) $ liftIO $
            emitCount timing "candidate_finalized_core_make_view" 1
          pure (ms_mod summary,view)
    canonicalViews <- fmap Map.fromList $ forM
      [(index,summary,input) | (index,ModuleNode _ summary) <- zip [0..] (mgModSummaries' loadGraph)
        , ms_hsc_src summary == HsSrcFile
        , Just input <- [canonicalOriginalFor summary]] $ \(index,summary,input) -> do
          installPreparedInterface (ms_mod_name summary) (canonicalOriginalHome input)
          view <- liftIO $ materializeCanonicalOriginalView compilerViewDirectory
            (index + Map.size candidateViews) certifiedEnv input summary
          pure (ms_mod summary,view)
    let canonicalizeLoadSummary summary =
          let original = ms_hspp_opts summary
              selected
                | ms_hsc_src summary == HsSrcFile
                , Just candidate <- Map.lookup (ms_mod_name summary) acceptedCandidates
                , ms_mod summary == ms_mod (admittedCandidateSummary candidate) =
                    candidateViews Map.! ms_mod summary
                | ms_hsc_src summary == HsSrcFile
                , Just canonical <- Map.lookup (ms_mod summary) canonicalViews = canonical
                | otherwise = summary
              flags = (canonicalizeDFlags original)
                { backend = backend original, ghcLink = ghcLink original }
          in forceFreshSource selected { ms_hspp_opts = flags }
    pendingFrontendsRef <- liftIO (newIORef Map.empty)
    pendingFinalizationsRef <- liftIO (newIORef Map.empty)
    requiredLoadedOwnersRef <- liftIO (newIORef Set.empty)
    beforeLoad <- getSession
    let canonicalHomes = Map.fromList
          [(ms_mod summary,canonicalOriginalHome input) | summary <- sourceOrder
            , Just input <- [canonicalOriginalFor summary]]
        selectedLoadHomes = Map.union (Map.fromList
          [(mi_module (hm_iface home),home) | home <- eltsHpt (hsc_HPT beforeLoad)
            , mi_module (hm_iface home) `Map.member` validatedMemo
                || mi_module (hm_iface home) `Map.member` canonicalViews]) canonicalHomes
        freshIngress summary = case Map.lookup (ms_mod summary) selectedLoadHomes of
          Just home -> pure (Left home)
          Nothing -> do
            when (freshSource summary) $ liftIO $
              modifyIORef' requiredLoadedOwnersRef (Set.insert (ms_mod summary))
            pure (Right (canonicalizeLoadSummary summary))
    -- Explicit candidate installation and retained-code loading issue this
    -- ordinary roster. Its entries do not confer native execution authority.
    admittedPostLoadHomesRef <- liftIO (newIORef Map.empty)
    let memoPhaseProducts = Map.fromList
          [(moduleName owner,payloadFinalized (gmePayload entry))
          | (owner,entry) <- Map.toAscList validatedMemo]
        sourceDependentOwners = Set.fromList
          [ms_mod summary | node@(ModuleNode _ summary) <- mgModSummaries' modGraphRaw
            , mkNodeKey node `Set.member` sourceDependents]
        ordinarySourceSummaries = Map.fromListWith (++)
          [(ms_mod summary,[summary]) | ModuleNode _ summary <- mgModSummaries' modGraphRaw
            , ms_hsc_src summary == HsSrcFile]
        plannedBootNodes = Set.fromList
          [mkNodeKey node | node@(ModuleNode _ summary) <- mgModSummaries' loadGraph
            , ms_hsc_src summary == HsBootFile]
        observedBootNodes = Set.fromList
          [mkNodeKey node | node@(ModuleNode _ summary) <- mgModSummaries' modGraphRaw
            , ms_hsc_src summary == HsBootFile]
        loadNodes = Set.fromList (map mkNodeKey (mgModSummaries' loadGraph))
        refuseHome :: String -> Module -> IO value
        refuseHome site owner = do
          emitCount timing ("phase_home_refusal." ++ site ++ "."
            ++ unitString (moduleUnit owner) ++ ":" ++ moduleNameString (moduleName owner)) 1
          if isWorldCell completedVariant then throwIO WorldCellCorrupt
            else throwIO (CompletedModuleHomeMismatch owner)
        phaseLabel = \case
          MakeModuleFrontend _ -> "make"
          CheckedModuleFrontend _ -> "checked"
          AfterLoadBarrier -> "after_load"
        makeBootOwned phase owner = case phase of
          MakeModuleFrontend summary ->
            let current = mkNodeKey (ModuleNode [] summary)
                boot = NodeKey_Module (ModNodeKeyWithUid
                  (GWIB (moduleName owner) IsBoot) (toUnitId (moduleUnit owner)))
            in ms_hsc_src summary == HsSrcFile
              && current `Set.member` loadNodes
              && current `Set.member` sourceDependents
              && owner `Set.member` sourceDependentOwners
              && boot `Set.member` plannedBootNodes
              && boot `Set.member` observedBootNodes
          CheckedModuleFrontend _ -> False
          AfterLoadBarrier -> False
        authoritativeHomesFor completed =
          let finalizedByName = Map.withoutKeys (Map.map finalizedHomeModInfo completed) acceptedNames
              memoByName = Map.fromList
                [(moduleName owner,home) | (owner,home) <- Map.toAscList selectedLoadHomes
                  , moduleName owner `Map.notMember` acceptedCandidates]
          in Map.union finalizedByName memoByName
        restoreAuthoritativeHomeAndClassify admission phase (environment,homes) (name,home) = do
          let iface = hm_iface home
              owner = mi_module iface
              summaries = Map.findWithDefault [] owner ordinarySourceSummaries
              install selected = hscUpdateHPT
                (\table -> addToHpt table name selected) environment
              installed selected = pure (install selected, Map.insert name (PhaseInstalledOrdinaryHome selected) homes)
          unless (name == moduleName owner && mi_hsc_src iface == HsSrcFile
              && moduleUnit owner == homeUnitAsUnit (hsc_home_unit environment)
              && (case admission of
                CurrentSourceAdmission -> not (isWorldCell completedVariant) || length summaries == 1
                CompletedPrefixAdmission -> True)) (refuseHome ("metadata." ++ phaseLabel phase) owner)
          case lookupHpt (hsc_HPT environment) name of
            Nothing -> case phase of
              AfterLoadBarrier | CurrentSourceAdmission <- admission -> installed home
              _ | owner `Set.member` sourceDependentOwners -> pure (environment,homes)
                | otherwise -> pure (environment,Map.insert name
                    (PhaseAvailableOrdinaryHome home {hm_linkable=emptyHomeModInfoLinkable}) homes)
            Just previous -> do
              unless (mi_module (hm_iface previous) == owner) (refuseHome ("metadata." ++ phaseLabel phase) owner)
              case mi_hsc_src (hm_iface previous) of
                HsBootFile
                  | makeBootOwned phase owner
                  , mi_iface_hash (mi_final_exts (hm_iface previous)) /= fingerprint0 ->
                      pure (environment,Map.insert name (PhaseBootHome previous) homes)
                HsSrcFile -> do
                  unless (sameWorldCellHome previous home) (refuseHome ("metadata." ++ phaseLabel phase) owner)
                  installed (if owner `Set.member` sourceDependentOwners then previous
                    else home {hm_linkable=hm_linkable previous})
                _ -> refuseHome ("source_kind." ++ phaseLabel phase) owner
        issuePhaseHomeAuthority completed phase environment = do
          completedPrefix <- case pepRegime plan of
            WorldPhaseEnvironment world -> case wmpOperation world of
              WorldCellSource _ _ (WorldCellPrefix _ (CompletedPrefixHomes selected _ _) _ _ _ _ _ _) _ _ _ ->
                hydratedOrdinaryInterfaces environment selected
              _ -> pure []
            _ -> pure []
          let authoritative = authoritativeHomesFor completed
          (restored,homes) <- foldM (restoreAuthoritativeHomeAndClassify CurrentSourceAdmission phase)
            (environment,Map.empty) (Map.toAscList authoritative)
          postLoadHomes <- readIORef admittedPostLoadHomesRef
          let restorePostLoadHome (current,known) (name,home) = do
                let iface = hm_iface home
                    owner = mi_module iface
                unless (name == moduleName owner && mi_hsc_src iface == HsSrcFile
                    && moduleUnit owner == homeUnitAsUnit (hsc_home_unit current)
                    && mi_iface_hash (mi_final_exts iface) /= fingerprint0) (refuseHome ("metadata." ++ phaseLabel phase) owner)
                selected <- case lookupHpt (hsc_HPT current) name of
                  Nothing -> pure home
                  Just previous -> do
                    unless (sameWorldCellHome previous home) (refuseHome ("metadata." ++ phaseLabel phase) owner)
                    pure home {hm_linkable=hm_linkable previous}
                pure (hscUpdateHPT (\table -> addToHpt table name selected) current,
                  Map.insert name (PhaseInstalledOrdinaryHome selected) known)
          (validated,admittedHomes) <- case phase of
            CheckedModuleFrontend _ -> foldM restorePostLoadHome (restored,homes) (Map.toAscList postLoadHomes)
            AfterLoadBarrier -> foldM restorePostLoadHome (restored,homes) (Map.toAscList postLoadHomes)
            _ -> pure (restored,homes)
          let classifySourceDependent known owner
                | Map.member (moduleName owner) authoritative
                    || Map.member (moduleName owner) known = pure known
                | otherwise = case lookupHpt (hsc_HPT validated) (moduleName owner) of
                    Nothing -> pure known
                    Just previous -> do
                      let iface = hm_iface previous
                          name = moduleName owner
                      unless (mi_module iface == owner
                          && moduleUnit owner == homeUnitAsUnit (hsc_home_unit validated)) (refuseHome ("metadata." ++ phaseLabel phase) owner)
                      case mi_hsc_src iface of
                        HsBootFile
                          | makeBootOwned phase owner
                          , mi_iface_hash (mi_final_exts iface) /= fingerprint0 ->
                              pure (Map.insert name (PhaseBootHome previous) known)
                        HsSrcFile
                          | name `Map.notMember` acceptedCandidates
                          , mi_iface_hash (mi_final_exts iface) /= fingerprint0
                          , MakeModuleFrontend _ <- phase ->
                              pure (Map.insert name (PhaseInstalledOrdinaryHome previous) known)
                          | name `Map.member` acceptedCandidates
                          , MakeModuleFrontend summary <- phase
                          , ms_hsc_src summary == HsSrcFile
                          , let current = mkNodeKey (ModuleNode [] summary)
                          , current `Set.member` loadNodes
                          , current `Set.member` sourceDependents
                          , mi_iface_hash (mi_final_exts iface) /= fingerprint0
                          , Just certified <- lookupHpt (hsc_HPT certifiedEnv) name
                          , sameWorldCellHome previous certified -> do
                              -- Accepted custody can be passive in Make's HPT.
                              -- It is not admitted as a current ordinary knot;
                              -- demanded decoded inputs still hydrate freshly.
                              emitCount timing ("phase_home_custody.accepted_unadmitted."
                                ++ unitString (moduleUnit owner) ++ ":" ++ moduleNameString name) 1
                              pure known
                        HsSrcFile
                          | AfterLoadBarrier <- phase
                          , name `Map.member` acceptedCandidates
                          , mi_iface_hash (mi_final_exts iface) /= fingerprint0
                          , [loaded] <- Map.findWithDefault [] owner ordinarySourceSummaries
                          , Just certified <- lookupHpt (hsc_HPT certifiedEnv) name
                          , sameWorldCellHome previous certified ->
                              pure (if mkNodeKey (ModuleNode [] loaded) `Set.member` loadNodes
                                then Map.insert name (PhaseInstalledOrdinaryHome previous) known else known)
                        _ -> refuseHome ("source_kind." ++ phaseLabel phase) owner
          currentHomes <- foldM classifySourceDependent admittedHomes (Set.toAscList sourceDependentOwners)
          let admitPrefixHome (current,known) (artifact,home) = do
                let iface = hm_iface home
                    owner = mi_module iface
                    name = moduleName owner
                    retainCurrent active = do
                      unless (sameWorldCellHome active home) (refuseHome ("prefix_conflict." ++ phaseLabel phase) owner)
                      pure (current,known)
                unless (owner == mkModule (stringToUnit (exactUnit artifact)) (mkModuleName (exactModule artifact))
                    && moduleUnit owner == homeUnitAsUnit (hsc_home_unit current))
                  (refuseHome ("prefix_owner." ++ phaseLabel phase) owner)
                case Map.lookup name known of
                  Just (PhaseInstalledOrdinaryHome active) -> retainCurrent active
                  Just (PhaseAvailableOrdinaryHome active) -> retainCurrent active
                  Just (PhaseBootHome boot) -> do
                    unless (mi_module (hm_iface boot) == owner && makeBootOwned phase owner
                        && mi_iface_hash (mi_final_exts (hm_iface boot)) /= fingerprint0)
                      (refuseHome ("prefix_boot." ++ phaseLabel phase) owner)
                    pure (current,known)
                  Nothing -> restoreAuthoritativeHomeAndClassify CompletedPrefixAdmission phase
                    (current,known) (name,home)
          (settled,selectedHomes) <- foldM admitPrefixHome (validated,currentHomes) completedPrefix
          forM_ (eltsHpt (hsc_HPT settled)) $ \home ->
            when (moduleName (mi_module (hm_iface home)) `Map.notMember` selectedHomes
                && mi_hsc_src (hm_iface home) /= HsSrcFile) (refuseHome ("unselected_boot." ++ phaseLabel phase) (mi_module (hm_iface home)))
          let directOrdinary summary = sourceImportOwners (summary {ms_srcimps=[]})
              imports = case phase of
                MakeModuleFrontend summary -> directOrdinary summary
                CheckedModuleFrontend summary -> directOrdinary summary
                AfterLoadBarrier -> Set.empty
          pure (PhaseHomeAuthority settled selectedHomes imports)
        beforeModule phase summary = measureGhc PhasePreparation $ do
          thread <- if loggerEnabled phaseHomeLogger LogTrace
            then Just . show <$> liftIO myThreadId else pure Nothing
          let fields = [("cycle",LogText (show requestIdentity))
                ,("phase",LogText (phaseLabel (phase summary)))
                ,("unit",LogText (unitString (moduleUnit (ms_mod summary))))
                ,("module",LogText (moduleNameString (ms_mod_name summary)))
                ,("target",LogBool (ms_mod_name summary == targetName))]
                ++ maybe [] (\value -> [("thread",LogText value)]) thread
          logTrace phaseHomeLogger "phase.prepare_begin" fields
          liftIO $ recordPhaseWork $ \work -> case phase summary of
            CheckedModuleFrontend _ -> work
              { checkedPhasePreparations=checkedPhasePreparations work + 1
              , passivePhasePreparations=passivePhasePreparations work +
                  if Map.member (ms_mod_name summary) acceptedCandidates
                      || isJust (canonicalOriginalFor summary) then 1 else 0 }
            MakeModuleFrontend _ -> work {makePhasePreparations=makePhasePreparations work + 1}
            AfterLoadBarrier -> work
          completed <- liftIO (readIORef finalizedModulesRef)
          let restorationPhase = phase summary
          authority <- getSession >>= liftIO . issuePhaseHomeAuthority completed restorationPhase
          let currentPhase = phaEnvironment authority
          setSession currentPhase
          beforeModulePhaseEnvironment (pepRegime plan)
            (Map.union completed memoPhaseProducts) selectedCanonicalInterfaces authority summary
          logTrace phaseHomeLogger "phase.prepare_end" fields
        originalPhaseHook = runPhaseHook (hsc_hooks beforeLoad)
        publishLoadedFinalization loaded = do
          let name = ms_mod_name (loadedSummary loaded)
              finalized = loadedFinalized loaded
          unless (name `Map.member` acceptedCandidates) $ do
            atomicModifyIORef' finalizedModulesRef (\known -> (Map.insert name finalized known, ()))
            when captureProducts $ atomicModifyIORef' productInterfacesRef
              (\known -> (Map.insert name (hm_iface (finalizedHomeModInfo finalized)) known, ()))
        runOriginalPhase :: TPhase a -> IO a
        runOriginalPhase phase = case originalPhaseHook of
          Nothing -> runPhase phase
          Just (PhaseHook hook) -> hook phase
        canonicalSummary summary = (restoreFreshSource summary)
          { ms_hspp_opts = canonicalizeDFlags (ms_hspp_opts (restoreFreshSource summary)) }
        canonicalEnvironment env summary = scopeRetainedSummaryHscEnv (canonicalSummary summary) env
        -- The actual selected summary owns target warnings. Authored LINE
        -- filenames cannot make an imported module impersonate that target.
        moduleDiagnosticLogger env summary
          | ms_mod summary == targetOwner && ms_hsc_src summary == HsSrcFile =
              pushLogHook (diagnosticCollectorHook TargetWarnings path warnRef errorRef)
                (hsc_logger env)
          | otherwise = hsc_logger env
        validateCandidateInterface env name iface =
          forM_ (Map.lookup name acceptedCandidates) $ \candidate -> do
            directory <- getTemporaryDirectory
            bytes <- serializeOriginalInterface env directory (set_mi_extra_decls Nothing iface)
            unless (hexBytes (SHA256.hash bytes) ==
                candidateInterfaceSha256 (admittedCandidateOriginal candidate)) $
              throwIO (CandidateInterfaceBytesMismatch name)
        validateCandidateHomeInterfaces env =
          forM_ (Map.keys acceptedCandidates) $ \name ->
            forM_ (lookupHpt (hsc_HPT env) name) $ \hmi ->
              validateCandidateInterface env name (hm_iface hmi)
        -- The full certified census describes availability, not selected roots.
        -- Resolve only those identities through the hydrated HMI's actual Names.
        originalInterfaceBindings env owner expectedSha nativeBinders = do
          home <- maybe (throwIO (OriginalNativeHomeMissing owner)) pure
            (lookupHpt (hsc_HPT env) (moduleName owner))
          unless (mi_module (hm_iface home) == owner) $
            throwIO (OriginalNativeInterfaceMismatch owner)
          directory <- getTemporaryDirectory
          bytes <- serializeOriginalInterface env directory (set_mi_extra_decls Nothing (hm_iface home))
          unless (hexBytes (SHA256.hash bytes) == expectedSha) $
            throwIO (OriginalNativeInterfaceMismatch owner)
          pure (Map.fromList
            [(idName identifier, identity)
            | identifier <- typeEnvIds (md_types (hm_details home))
            , nameModule_maybe (idName identifier) == Just owner
            , isNothing (nullaryWorkerConstructor identifier)
            , let identity = preparedRootIdentity identifier
            , identity `Set.member` nativeBinders])
        availableNativeInputBasis env sourceOwners = do
          worldBindings <- readIORef worldNativeInputsRef
          candidateBindings <- forM (Map.toAscList acceptedCandidates) $ \(name, admission) -> do
            home <- maybe (throwIO (CandidateOriginalHomeMissing name)) pure
              (lookupHpt (hsc_HPT env) name)
            let candidate = admittedCandidateOriginal admission
                owner = mkModule (stringToUnit (candidateUnit candidate))
                  (mkModuleName (candidateModule candidate))
                nativeBinders = Set.fromList
                  [binder | group <- candidateGroups candidate
                    , binder <- candidateGroupBinders group]
            unless (mi_module (hm_iface home) == owner) $
              throwIO (CandidateInterfaceBytesMismatch name)
            bindings <- originalInterfaceBindings env owner (candidateInterfaceSha256 candidate) nativeBinders
            let groups = Map.fromList [(binder,group) | group <- candidateGroups candidate
                  , binder <- candidateGroupBinders group]
            Map.traverseWithKey (\name identity -> case Map.lookup identity groups of
              Nothing -> throwIO (OriginalNativeNameConflict name)
              Just group -> pure (identity,CandidateNativeInput admission group)) bindings
          nativeBindings <- forM
            [(scope,original) | scope <- maybe [] pure (pvExactScope completedVariant)
              , original <- scopeAvailableOriginalProducts scope] $ \(scope,original) -> do
            let owner = mkModule (stringToUnit (originalUnit original)) (mkModuleName (originalModule original))
                nativeBinders = Set.fromList
                  [binder | group <- originalGroups original, binder <- originalBinders group]
            bindings <- originalInterfaceBindings env owner (originalIfaceSha256 original) nativeBinders
            let groups = Map.fromList [(binder,group) | group <- originalGroups original
                  , binder <- originalBinders group]
            Map.traverseWithKey (\name identity -> case Map.lookup identity groups of
              Nothing -> throwIO (OriginalNativeNameConflict name)
              Just group -> pure (identity,ExactNativeInput scope original group)) bindings
          unless (Map.null (pvWorldOriginalBindings variant)) $
            throwIO (userError "prior native bindings require their certified backing")
          selected <- foldM (\known bindings -> do
            forM_ (Map.keys bindings) $ \name -> when (Map.member name known)
              (throwIO (OriginalNativeNameConflict name))
            pure (Map.union known bindings)) worldBindings (candidateBindings ++ nativeBindings)
          let moduleRows =
                [(ms_mod (admittedCandidateSummary admission), CandidateNativeModule admission)
                  | admission <- Map.elems acceptedCandidates]
                ++ [(mkModule (stringToUnit (originalUnit original)) (mkModuleName (originalModule original)),
                    ExactNativeModule scope original)
                  | scope <- maybe [] pure (pvExactScope variant)
                  , original <- scopeAvailableOriginalProducts scope]
                ++ [(owner, WorldOriginalNativeModule reference)
                  | (owner,references) <- Map.toAscList nativeOriginalInputs
                  , reference <- Set.toAscList references]
          moduleOwners <- foldM (\known (owner,backing) -> do
            when (Map.member owner known || owner `Set.member` sourceOwners)
              (throwIO (OriginalNativeInputOwnerConflict owner))
            pure (Map.insert owner backing known)) Map.empty moduleRows
          pure (StageNativeInputBasis selected moduleOwners
            (Map.fromList (maybe [] canonicalOriginalInputEntries canonicalOriginalInputs)))
        retainLoaded pending iface = do
          unless (mi_module iface == ms_mod (pendingSummary pending)) $
            throwIO LoadedFinalizationOwnerMismatch
          let skinny = set_mi_extra_decls Nothing iface
          finalized <- newFinalizedModule (pendingEnvironment pending)
            (HomeModInfo skinny (pendingDetails pending) emptyHomeModInfoLinkable)
            (pendingTidyGuts pending)
          let loaded = freshLoadedModule (pendingSummary pending) (pendingFacts pending)
                (pendingOutput pending) finalized
              name = ms_mod_name (pendingSummary pending)
          -- A candidate's bytecode may be needed by a splice. Its recompilation
          -- may not supply a different interface to an importer while the old
          -- certified product remains selected downstream.
          validateCandidateInterface (pendingEnvironment pending) name skinny
          let owner = ms_mod (pendingSummary pending)
          duplicate <- atomicModifyIORef' loadedModulesRef (\known ->
            if Map.member owner known then (known, True)
            else (Map.insert owner loaded known, False))
          when duplicate (throwIO (DuplicateLoadedFinalization owner))
          publishLoadedFinalization loaded
        canonicalLoadPhase :: TPhase a -> IO a
        canonicalLoadPhase (T_Hsc phaseEnv summary)
          | ms_hsc_src summary == HsSrcFile = do
              let summaryC = canonicalSummary summary
                  env = canonicalEnvironment phaseEnv summary
                  originalBackend = backend (hsc_dflags phaseEnv)
              unless (not (backendGeneratesCode originalBackend) || backendCanReuseLoadedCode originalBackend) $
                throwIO UnsupportedLoadBackend
              when (isJust (hscFrontendHook (hsc_hooks phaseEnv))) (throwIO CustomLoadFrontendHook)
              when (ms_mod_name summary `Map.member` acceptedCandidates
                  || isJust (canonicalOriginalFor summary)) $
                throwIO (CandidateFrontendReplayRefused (ms_mod_name summary))
              validateCandidateHomeInterfaces env
              -- GHC make supplies the dependency HPT for this exact phase.
              -- Never mutate or reuse the outer Ghc Session from a load hook.
              session <- Session <$> newIORef env
              reflectGhc (do
                beforeModule MakeModuleFrontend summaryC
                when (ms_mod summaryC == targetOwner) $ liftIO (writeIORef targetCaptureRef Nothing)
                current <- getSession
                parsed <- if ms_mod summaryC == targetOwner then pure (matchedImportDriver matchedImports)
                  else parseModule summaryC
                let quotes = frontendQuasiQuotes parsed
                (transformed,importPrepared) <- liftIO $ if ms_mod summaryC == targetOwner
                  then do
                    checkedValues <- phaseCheckedValueImports plan
                    owned <- prepareImportAdmission completedVariant selectedCanonicalInterfaces targetName current summaryC checkedValues matchedImports
                    pure (preparedImportModule owned,Just owned)
                  else do
                    native <- nativeParsedModuleFor parsed >>= pvTransformParsed completedVariant (pvWorldSources completedVariant) selectedCanonicalInterfaces targetName current summaryC
                    pure (native,Nothing)
                ((tcg, expression), warnings) <- liftIO $ checkFrontend current summaryC parsed transformed
                liftIO (recordImportFrontend targetImportFrontendRef importPrepared tcg)
                liftIO (validateCompilationFamilies current tcg)
                liftIO $ do
                  atomicModifyIORef' pendingFrontendsRef (\known ->
                    (Map.insert (ms_mod summaryC) (quotes, current, expression) known, ()))
                  when (ms_mod_name summaryC == targetName) (writeIORef targetEnvironmentRef (Just tcg))
                  reuseEvent SourceFrontend ReuseWork Absent summaryC
                  when (isWorldCell completedVariant) $ emitCount timing
                    ("world.cell.source_frontends." ++ unitString (moduleUnit (ms_mod summaryC))
                      ++ ":" ++ moduleNameString (ms_mod_name summaryC)) 1
                  when timing $ compilerDiagnostic $
                    "tidepool-canonical-frontend module=" ++ moduleNameString (ms_mod_name summaryC)
                pure (FrontendTypecheck tcg, warnings)) session
        canonicalLoadPhase (T_Hsc phaseEnv summary) =
          runPhase (T_Hsc (exactHomeInstancesFor summary phaseEnv) summary)
        canonicalLoadPhase (T_HscPostTc phaseEnv summary (FrontendTypecheck tcg) tcWarnings oldHash)
          | ms_hsc_src summary == HsSrcFile = do
              (quotes, env, expression) <- atomicModifyIORef' pendingFrontendsRef (\known ->
                (Map.delete (ms_mod summary) known, Map.lookup (ms_mod summary) known))
                >>= maybe (throwIO MissingLoadedFrontend) pure
              let summaryC = canonicalSummary summary
              (typedEnv, typedSegment) <- prepareTypedTarget moduleDiagnosticLogger selectedCanonicalInterfaces hostBindingOriginAdmissions summaryC env tcg expression
              let flags = hsc_dflags typedEnv
                  resultRoots = [idName identifier | pepKeepPrivateResult plan
                    , ms_mod_name summaryC == targetName
                    , identifier <- typeEnvIds (tcg_type_env tcg)
                    , occNameString (nameOccName (idName identifier)) `elem` pepResultBinders plan
                    , nameModule_maybe (idName identifier) == Just (ms_mod summaryC)]
              modifyIORef' (tcg_keep tcg) (`extendNameSetList` resultRoots)
              (desugared0, dsWarnings) <- timeDetailPhase timing "ghc_load_desugar"
                (moduleNameString (ms_mod_name summaryC)) $
                runHsc' typedEnv (hscDesugar' (ms_location summaryC) tcg)
              desugared <- installSegment typedEnv typedSegment desugared0
              printOrThrowDiagnostics (moduleDiagnosticLogger env summaryC) (initPrintConfig flags) (initDiagOpts flags)
                (unionMessages tcWarnings dsWarnings)
              captureSourceDependenciesFor typedEnv desugared
              traceNativeUses "load.before_simplify" (mg_module desugared) (mg_binds desugared)
              plugins <- readIORef (tcg_th_coreplugins tcg)
              simplified <- timeDetailPhase timing "ghc_load_simplify"
                (moduleNameString (ms_mod_name summaryC)) (hscSimplify typedEnv plugins desugared)
              traceNativeUses "load.after_simplify" (mg_module simplified) (mg_binds simplified)
              (tidy, details) <- hscTidy typedEnv simplified
              traceNativeUses "load.after_tidy" (cg_module tidy) (cg_binds tidy)
              roots <- directPackageImports packageSource env tcg
              files <- readIORef (tcg_dependent_files tcg)
              bindingFacts <- evaluate (captureSourceBindingFacts (mg_binds simplified))
              output <- evaluate (ModuleOutput (mg_module simplified) bindingFacts)
              facts <- evaluate (captureModuleFacts
                (captureBindingModuleReferences (mg_binds desugared)) roots
                (not (null files)) quotes)
              let partial = force (mkPartialIface typedEnv (cg_binds tidy) details summaryC
                    (tcg_import_decls tcg) simplified)
                  pending = PendingFinalization summaryC facts output tidy details typedEnv
                  action = HscRecomp tidy (ms_location summaryC) partial oldHash
              when (ms_mod summaryC == targetOwner) $
                writeIORef targetCaptureRef (Just (TargetCaptureFacts targetOwner
                  (capturedBindingDisplay evalUserBinder tcg) (capturedCellBinderPins env tcg)
                  (foldr (<|>) Nothing [capturedBindingType name tcg | name <- pepResultBinders plan])))
              reuseEvent FinalizedCore ReuseWork Absent summaryC
              reuseEvent Interface ReuseWork Absent summaryC
              when timing $ compilerDiagnostic $
                "tidepool-canonical-finalization module=" ++ moduleNameString (ms_mod_name summaryC)
              if not (backendGeneratesCode (backend (hsc_dflags phaseEnv)))
                then do
                  iface <- mkFullIface typedEnv partial Nothing Nothing NoStubs []
                  hscMaybeWriteIface (hsc_logger env) flags True iface oldHash (ms_location summaryC)
                  retainLoaded pending iface
                  pure (HscUpdate (set_mi_extra_decls Nothing iface))
                else if backendCanReuseLoadedCode (backend (hsc_dflags phaseEnv))
                  then do
                    atomicModifyIORef' pendingFinalizationsRef (\known ->
                      (Map.insert (ms_mod summaryC) pending known, ()))
                    pure action
                  else throwIO UnsupportedLoadBackend
        canonicalLoadPhase (T_HscBackend pipe phaseEnv name HsSrcFile location action@HscRecomp{}) = do
          unless (backendCanReuseLoadedCode (backend (hsc_dflags phaseEnv))) $
            throwIO UnsupportedLoadBackend
          let owner = cg_module (hscs_guts action)
          pending <- atomicModifyIORef' pendingFinalizationsRef (\known ->
            (Map.delete owner known, Map.lookup owner known))
            >>= maybe (throwIO MissingLoadedFinalization) pure
          let env = hscUpdateFlags (\flags -> flags
                { backend = backend (hsc_dflags phaseEnv), ghcLink = ghcLink (hsc_dflags phaseEnv) })
                (pendingEnvironment pending)
          result@(_, iface, _, _) <- runOriginalPhase
            (T_HscBackend pipe env name HsSrcFile location action)
          retainLoaded pending iface
          let (files, _, linkable, output) = result
          pure (files, set_mi_extra_decls Nothing iface, linkable, output)
        canonicalLoadPhase phase = runOriginalPhase phase
        targetPhase :: TPhase a -> Bool
        targetPhase (T_Hsc _ summary) = ms_mod_name summary == targetName
        targetPhase (T_HscPostTc _ summary _ _ _) = ms_mod_name summary == targetName
        targetPhase (T_HscBackend _ _ name _ _ _) = name == targetName
        targetPhase _ = False
        loadFailureOrigin :: TPhase a -> CanonicalLoadOrigin
        loadFailureOrigin (T_Hsc _ summary) = LoadFrontend (ms_mod_name summary)
        loadFailureOrigin (T_HscPostTc _ summary _ _ _) = LoadFinalization (ms_mod_name summary)
        loadFailureOrigin (T_HscBackend _ _ name _ _ _) = LoadBackend name
        loadFailureOrigin _ = OtherLoadPhase
        captureCanonicalFailure :: TPhase a -> IO a
        captureCanonicalFailure phase = inDiagnosticScope handlerDiagnostics $ observeLoadFailure loadFailureOwner
          (loadFailureOrigin phase) (targetPhase phase) (observedCanonicalLoad phase)
        observedCanonicalLoad :: TPhase a -> IO a
        observedCanonicalLoad phase@(T_Hsc _ summary)
          | ms_hsc_src summary == HsSrcFile = timeTaskDetailPhase timing
              "compile" "source_frontend_task_service" (Just reuseContext) Nothing
              (TaskOwner (ms_mod summary) (Just (show (ms_hs_hash summary))) Nothing WholeModuleTask)
              (canonicalLoadPhase phase)
        observedCanonicalLoad phase@(T_HscPostTc _ summary (FrontendTypecheck _) _ _)
          | ms_hsc_src summary == HsSrcFile = timeTaskDetailPhase timing
              "compile" "source_finalization_task_service" (Just reuseContext) Nothing
              (TaskOwner (ms_mod summary) (Just (show (ms_hs_hash summary))) Nothing WholeModuleTask)
              (canonicalLoadPhase phase)
        observedCanonicalLoad phase = canonicalLoadPhase phase
    when (isJust originalPhaseHook) (liftIO (throwIO CustomLoadPhaseHook))
    when (isJust (hscFrontendHook (hsc_hooks beforeLoad))) (liftIO (throwIO CustomLoadFrontendHook))
    -- The outer extraction flags use NoLink, so GHC Make's LinkInMemory
    -- unload branch is inactive. This owner already selected the compatible
    -- executable epoch before planning; per-file TH backends do not change it.
    -- Make prefers its cached interface over the current summary's staged
    -- interface. An admitted original owns that choice now; remove its prior
    -- interface and linkable together. Only this cycle's selected memo or
    -- canonical interfaces may enter Make through its cache; an unowned disk interface
    -- cannot stand in for a fresh canonical finalization.
    let candidateOwners = Set.fromList
          [ms_mod (admittedCandidateSummary candidate) | candidate <- Map.elems acceptedCandidates]
        currentLoadInterfaces = Map.union (Map.map (hm_iface . finalizedHomeModInfo .
          loadedFinalized . (\entry -> payloadLoaded (sourceSummaries Map.! payloadOwner (gmePayload entry)) (gmePayload entry))) validatedMemo)
          (Map.map hm_iface canonicalHomes)
        sourceSummaries = Map.fromList [(ms_mod summary,summary) | ModuleNode _ summary <- mgModSummaries' modGraphRaw]
        keepCurrent iface = mi_module iface `Set.notMember` candidateOwners && case Map.lookup (mi_module iface) currentLoadInterfaces of
          Nothing -> False
          Just original -> mi_hsc_src iface == mi_hsc_src original
            && mi_iface_hash (mi_final_exts iface) == mi_iface_hash (mi_final_exts original)
        loadCache = Just (filterModIfaceCache keepCurrent (cycleInterfaceCache cycleState))
    -- Fresh providers compile after exact hydration under the same canonical
    -- frontend/finalization owner as GHC Make. Restore only this owner's
    -- temporary fields; the plan's Core-expression link hook remains in force
    -- until its result-environment boundary. Direct provider ingress consumes
    -- the selected memo's refreshed HMI, a staged original or a fresh source;
    -- GHC's disk recompilation status cannot choose that owner.
    let withCanonicalLoadHooks :: Ghc a -> Ghc a
        withCanonicalLoadHooks action = reifyGhc $ \session -> bracket
          (reflectGhc (getSession >>= \env -> setSession env
            { hsc_hooks = (hsc_hooks env)
                { runPhaseHook = Just (PhaseHook captureCanonicalFailure) }
            , hsc_dflags = (hsc_dflags env)
                { parMakeCount = Just (ParMakeThisMany (compilerModuleJobs executionGrant)) } }) session)
          (const (reflectGhc (getSession >>= \env -> setSession env
            { hsc_hooks = (hsc_hooks env) { runPhaseHook = originalPhaseHook }
            , hsc_dflags = (hsc_dflags env)
                { parMakeCount = parMakeCount (hsc_dflags beforeLoad) } }) session))
          (const (reflectGhc action session))
    -- In a bare World cell the checked support has no lexical or operand
    -- transition, and no boot knot can depend on the current frontend.
    let shareCheckedRoster :: Bool
        shareCheckedRoster = case pepRegime plan of
          WorldPhaseEnvironment world
            | WorldCellSource _ _ (WorldCellPrefix _ EmptyPrefixHomes graph _ _ _ _ _) _ _ _ <- wmpOperation world ->
                null (mgModSummaries' graph)
                && null (worldImportEntries (wmpImportBasis world))
                && null (hydratedInterfaceProducts (hydratedExactInputs (wmpImportHydrated world)))
                && isNothing (wmpOperand world)
                && Set.null observedBootNodes && Set.null plannedBootNodes
                && Set.null sourceDependentOwners
          _ -> False
        directCandidate = do
          PrepareStg <- pure preparation
          WorldPhaseEnvironment world <- pure (pepRegime plan)
          -- Only the driver can extend the lexical environment. A private
          -- expression always runs its own checked phase, including prefix,
          -- operand and value selection, against the receiving HPT. The
          -- closed support need not replay any of those transitions.
          guard (closedWorldCellPurpose (pvPurpose completedVariant)
            && (privateTarget || (shareCheckedRoster && wmpOffset world == 0
              && isNothing (pvWorldCompletedDependencies completedVariant) && Map.null canonicalHomes))
            && not (moduleDemandHasBashQuotes (wmpParsedDemand world))
            && Map.null acceptedCandidates && Set.null observedBootNodes && Set.null plannedBootNodes
            && not (wholeGraphDiagnostics (hsc_dflags beforeLoad)))
          (support,[driver]) <- pure (break ((== targetOwner) . ms_mod) (pepSummaries plan))
          let nodes = mgModSummaries' modGraphRaw
              ordinary summary = ms_hsc_src summary == HsSrcFile && null (ms_srcimps summary)
                && not (wholeGraphDiagnostics (ms_hspp_opts summary))
              selected summary = case canonicalOriginalFor summary of
                Just original -> Just (CanonicalObservation summary original)
                Nothing -> CachedObservation summary <$> Map.lookup (ms_mod summary) validatedMemo
          guard (not (null support) && length support == Map.size validatedMemo + Map.size canonicalHomes
            && length nodes == length support + 1 && all ordinary (driver:support)
            && (privateTarget || length (eltsHpt (hsc_HPT beforeLoad)) == Map.size validatedMemo)
            && not (any (elem (mkNodeKey (ModuleNode [] driver)) . nodeDependencies False) nodes))
          checked <- traverse selected support
          pure (checked,driver)
    -- A canonical input carries its own completed HOME. For ordinary
    -- sources require a selected version. Neither a matching module name
    -- nor a matching interface fingerprint can replace a details knot.
    directDriver <- liftIO $ case directCandidate of
      Nothing -> pure Nothing
      Just (support,driver) -> do
        versions <- readIORef selectedVersionsRef
        let installed owner expected = case lookupHpt (hsc_HPT beforeLoad) (moduleName owner) of
              Just actual | sameWorldCellHome expected actual -> do
                left <- evaluate (hm_details expected) >>= makeStableName
                right <- evaluate (hm_details actual) >>= makeStableName
                pure (left == right)
              _ -> pure False
            selected = Map.union canonicalHomes (Map.map completedModuleHome
              (Map.restrictKeys versions (Map.keysSet validatedMemo)))
        intact <- if Map.size selected /= length support then pure False
          else and <$> mapM (uncurry installed) (Map.toList selected)
        if not intact then pure Nothing else do
          requireSourceObservation sourceObservation modGraphRaw
          emitCount timing "world.cell.direct_driver_modules" (fromIntegral (length support))
          pure (Just (support,driver))
    when (isNothing directDriver) $ withCanonicalLoadHooks $ do
      liftIO (writeIORef requiredLoadedOwnersRef (Set.fromList
        [ms_mod summary | ModuleNode _ summary <- mgModSummaries' loadGraph, freshSource summary]))
      loadT0 <- monotonicTime
      loadResources <- beginResourceTiming timing
      liftIO markInterpreterMutation
      loadFlag <- load' loadCache loadHowMuch
        dependencyDiagnostic (Just batchMsg)
        (scopeRetainedModuleGraph (mapMG canonicalizeLoadSummary loadGraph))
      case loadFlag of
        Failed -> do
          liftIO (rethrowLoadFailure timing loadFailureOwner)
          diagnostics <- liftIO (nub . reverse <$> readIORef errorRef)
          liftIO $ throwIO $ if null diagnostics
            then DependencyWorkerFailure
            else DependencySourceFailure diagnostics
        Succeeded -> do
          -- Observations cannot replace Make's outcome. Cancellation remains
          -- effective, including while emitting successful-load diagnostics.
          reifyGhc $ \session -> void $ trySynchronous $ flip reflectGhc session $ do
            loadT1 <- monotonicTime
            endResourceTiming loadResources "compile" "ghc_load"
            -- This row measures load' alone, alongside the flat ghc_setup row.
            liftIO (emitPhase timing "ghc_load" (elapsedMs loadT0 loadT1))
            when (timing && case preparation of CheckOnly -> True; _ -> False) $ do
              loadedEnv <- getSession
              forM_ (mgModSummaries' loadGraph) $ \node -> case node of
                  ModuleNode _ summary
                    | ms_hsc_src summary == HsSrcFile
                    , ms_mod_name summary /= targetName
                    , Just hmi <- lookupHpt (hsc_HPT loadedEnv) (ms_mod_name summary)
                    , let linkable = hm_linkable hmi
                    , isJust (homeMod_bytecode linkable) || isJust (homeMod_object linkable) ->
                        liftIO $ compilerDiagnostic $
                          "tidepool-checked-dependency-executable module="
                            ++ moduleNameString (ms_mod_name summary)
                            ++ " bytecode=" ++ show (isJust (homeMod_bytecode linkable))
                            ++ " object=" ++ show (isJust (homeMod_object linkable))
                  _ -> pure ()
          getSession >>= liftIO . validateCandidateHomeInterfaces
          current <- getSession
          completed <- liftIO (readIORef finalizedModulesRef)
          initialAuthority <- liftIO (issuePhaseHomeAuthority completed AfterLoadBarrier current)
          ready <- liftIO (advancePhaseAuthorityEnvironment initialAuthority ((phaEnvironment initialAuthority)
            {hsc_mod_graph=mapMG restoreFreshSource (hsc_mod_graph (phaEnvironment initialAuthority))}))
          setSession (phaEnvironment ready)
          loadPhaseExecution plan ready freshIngress
          installCandidatePhaseHomes ready
          afterInstall <- getSession
          let postLoadOwners = Set.fromList
                (map (ms_mod . admittedCandidateSummary) (Map.elems acceptedCandidates) ++ phaseExecutionOwners plan)
          loadedHomes <- liftIO $ forM (Set.toAscList postLoadOwners) $ \owner -> do
            home <- maybe (throwIO (CompletedModuleHomeMissing owner)) pure
              (lookupHpt (hsc_HPT afterInstall) (moduleName owner))
            unless (mi_module (hm_iface home) == owner && mi_hsc_src (hm_iface home) == HsSrcFile
                && mi_iface_hash (mi_final_exts (hm_iface home)) /= fingerprint0)
              (throwIO (CompletedModuleHomeMismatch owner))
            pure (moduleName owner,home)
          let postLoadHomes = Map.fromList loadedHomes
          liftIO (writeIORef admittedPostLoadHomesRef postLoadHomes)
          completedAfterCode <- liftIO (readIORef finalizedModulesRef)
          finalAuthority <- getSession >>= liftIO . issuePhaseHomeAuthority completedAfterCode AfterLoadBarrier
          afterLoadPhaseEnvironment plan selectedCanonicalInterfaces finalAuthority
          pending <- liftIO (readIORef pendingFinalizationsRef)
          quotes <- liftIO (readIORef pendingFrontendsRef)
          unless (Map.null pending && Map.null quotes) $
            liftIO $ throwIO UnfinishedLoadedFrontend
    -- Completed source products use the same ordinary-source selection as
    -- memo admission. Boot summaries share a Module with their implementation
    -- and must not replace its summary in this owner-keyed view.
    capturedModules <- liftIO (readIORef loadedModulesRef)
    let sourceSummariesByOwner = Map.fromList
          [(ms_mod summary,summary) | summary <- sourceOrder]
        cachedModules = Map.mapMaybeWithKey (\owner entry ->
          (\summary -> payloadLoaded summary (gmePayload entry))
            <$> Map.lookup owner sourceSummariesByOwner) validatedMemo
        cachedOnly = Map.difference cachedModules capturedModules
        loadedModules = Map.union capturedModules cachedOnly
    liftIO (emitCount timing "transaction_reused_source_products" (toInteger
      (Map.size cachedOnly)))
    forM_ (Map.elems capturedModules) $ \loaded -> do
      let summary = loadedSummary loaded
      when (ms_mod summary /= targetOwner) $
        liftIO $ modifyIORef' memoRef (Map.insert (ms_mod_name summary)
          (GutsMemoEntry (memoValidity summary (loadedFinalized loaded))
            (ValidationOnly (loadedFacts loaded) (loadedOutput loaded) (loadedAcquisition loaded))
            requestIdentity (memoDiagnosticWitnesses summary)))
    forM_ (Map.toList cachedOnly) $ \(owner,loaded) -> do
      liftIO (publishLoadedFinalization loaded)
      entry <- maybe (liftIO (throwIO (CompletedModuleHomeMissing owner))) pure
        (Map.lookup owner validatedMemo)
      requireLoadedMemoHome (loadedSummary loaded) entry
    let summaries0 = pepSummaries plan
    let summaries = [ ms | ms <- summaries0, ms_hsc_src ms == HsSrcFile ]
    when (null summaries) $
      liftIO $ ioError (userError (pvLabel completedVariant ++ ": empty module graph"))
    let compileExecutable = do
          -- One shared outer logger lock protects the request's diagnostic
          -- hooks for every acquired lowering/recovery task. Per-task logger
          -- locks would still race the same underlying collector.
          currentLogger <- hsc_logger <$> getSession
          loweringLogger <- liftIO (makeThreadSafe currentLogger)
          -- These summed phases cover deferred finalization only. Canonical
          -- frontend work performed by the load hooks belongs to 'ghc_load'.
          tcMsRef <- liftIO (newIORef (0 :: Integer))
          loweringMsRef <- liftIO (newIORef (0 :: Integer))
          -- Deferred desugaring and simplification retain their summed wall
          -- counters; per-module detail spans identify the actual GHC work.
          dsMsRef  <- liftIO (newIORef (0 :: Integer))
          c2cMsRef <- liftIO (newIORef (0 :: Integer))
          frontCountRef <- liftIO (newIORef (0 :: Int))
          backCountRef <- liftIO (newIORef (0 :: Int))
          preparedCountRef <- liftIO (newIORef (0 :: Int))
          -- Per-module wall time: front (typecheck +
          -- desugar) and back (core2core) halves keyed by module name and SUMMED
          -- into one entry per module via 'Map.insertWith'. The compile summary uses
          -- the top three; detailed per-module output remains timing-gated.
          moduleMsRef <- liftIO (newIORef (Map.empty :: Map.Map String Integer))
          interfaceMsRef <- liftIO (newIORef (0 :: Integer))
          moduleInterfaceMsRef <- liftIO (newIORef (Map.empty :: Map.Map String Integer))
          let targetModName' = targetName
              targetModName = moduleNameString targetModName'
              recordInterface modSum = \case
                Nothing -> pure ()
                Just ms -> do
                  let name = moduleNameString (ms_mod_name modSum)
                  modifyIORef' interfaceMsRef (+ ms)
                  modifyIORef' moduleInterfaceMsRef (Map.insertWith (+) name ms)
                  modifyIORef' moduleMsRef (Map.insertWith (+) name ms)
              -- Deferred source modules use the same canonical policy. Load
              -- captures are consumed directly and never enter this frontend.
              compileFront modSum0 = do
                liftIO (modifyIORef' frontCountRef (+ 1))
                let modSum = canonicalSummary modSum0
                when (ms_mod modSum == targetOwner) $ liftIO (writeIORef targetCaptureRef Nothing)
                typecheckEnv <- getSession
                ((tcGblEnv, quasiQuoteUse, expression), tcMs) <- timeSection $
                  timeDetailPhase timing "typecheck" (moduleNameString (ms_mod_name modSum)) $ do
                    parsed <- if ms_mod modSum == targetOwner then pure (matchedImportDriver matchedImports)
                      else parseModule modSum
                    let quotes = frontendQuasiQuotes parsed
                    (transformed,importPrepared) <- liftIO $ if ms_mod modSum == targetOwner
                      then do
                        checkedValues <- phaseCheckedValueImports plan
                        owned <- prepareImportAdmission completedVariant selectedCanonicalInterfaces targetName typecheckEnv modSum checkedValues matchedImports
                        pure (preparedImportModule owned,Just owned)
                      else do
                        native <- nativeParsedModuleFor parsed >>= pvTransformParsed completedVariant (pvWorldSources completedVariant) selectedCanonicalInterfaces targetName typecheckEnv modSum
                        pure (native,Nothing)
                    ((tcg, expression), warnings) <- liftIO $ checkFrontend typecheckEnv modSum parsed transformed
                    liftIO (recordImportFrontend targetImportFrontendRef importPrepared tcg)
                    let flags = ms_hspp_opts modSum
                    liftIO (printOrThrowDiagnostics (moduleDiagnosticLogger typecheckEnv modSum)
                      (initPrintConfig flags) (initDiagOpts flags) warnings)
                    familyEnvironment <- getSession
                    liftIO (validateCompilationFamilies familyEnvironment tcg)
                    pure (tcg, quotes, expression)
                liftIO (reuseEvent SourceFrontend ReuseWork Absent modSum)
                when (isWorldCell completedVariant) $ liftIO $ emitCount timing
                  ("world.cell.source_frontends." ++ unitString (moduleUnit (ms_mod modSum))
                    ++ ":" ++ moduleNameString (ms_mod_name modSum)) 1
                when (ms_mod_name modSum == targetName) $
                  liftIO (writeIORef targetEnvironmentRef (Just tcGblEnv))
                liftIO (modifyIORef' tcMsRef (+ tcMs))
                hscEnv0 <- getSession
                -- Make scopes the summary before resolving demand. Re-scoping
                -- the newly installed target plugin changes its interface stamp.
                let native
                      | isJust directDriver || (privateTarget && ms_mod modSum == targetOwner) = hscEnv0
                      | otherwise = scopeRetainedSummaryHscEnv modSum hscEnv0
                (hscEnv, typedSegment) <- liftIO (prepareTypedTarget moduleDiagnosticLogger selectedCanonicalInterfaces hostBindingOriginAdmissions modSum
                  native tcGblEnv expression)
                setSession hscEnv
                when (ms_mod modSum == targetOwner) $ liftIO $
                  writeIORef targetCaptureRef (Just (TargetCaptureFacts targetOwner
                    (capturedBindingDisplay evalUserBinder tcGblEnv)
                    (capturedCellBinderPins hscEnv tcGblEnv)
                    (foldr (<|>) Nothing [capturedBindingType name tcGblEnv | name <- pepResultBinders plan])))
                packageRoots <- liftIO (directPackageImports packageSource hscEnv tcGblEnv)
                when (ms_mod_name modSum == targetModName') $ liftIO $ compilerDiagnostic $
                  "tidepool-target phase=desugar module=" ++ targetModName
                dependentFiles <- liftIO (readIORef (tcg_dependent_files tcGblEnv))
                when (timing && not (null dependentFiles)) $ liftIO $ compilerDiagnostic $
                  "tidepool-dependent-files module=" ++ moduleNameString (ms_mod_name modSum)
                    ++ " files=" ++ show dependentFiles
                let resultRoots = [idName identifier | pepKeepPrivateResult plan, ms_mod_name modSum == targetModName'
                      , identifier <- typeEnvIds (tcg_type_env tcGblEnv)
                      , occNameString (nameOccName (idName identifier)) `elem` pepResultBinders plan
                      , nameModule_maybe (idName identifier) == Just (ms_mod modSum)]
                liftIO $ modifyIORef' (tcg_keep tcGblEnv) (`extendNameSetList` resultRoots)
                (desugared0, dsMs) <- timeSection $
                  timeDetailPhase timing "deferred_desugar" (moduleNameString (ms_mod_name modSum)) $
                    liftIO (hscDesugar (hscEnv {hsc_logger=moduleDiagnosticLogger hscEnv modSum})
                      modSum tcGblEnv >>= installSegment hscEnv typedSegment)
                let retainResult identifier = if idName identifier `elem` resultRoots
                      then setIdExported identifier else identifier
                    retainBinding (NonRec identifier rhs) = NonRec (retainResult identifier) rhs
                    retainBinding (Rec bindings) = Rec [(retainResult identifier,rhs) | (identifier,rhs) <- bindings]
                    desugared = desugared0 {mg_binds = map retainBinding (mg_binds desugared0)}
                liftIO (modifyIORef' loweringMsRef (+ dsMs))
                liftIO (modifyIORef' dsMsRef (+ dsMs))
                liftIO (modifyIORef' moduleMsRef
                          (Map.insertWith (+) (moduleNameString (ms_mod_name modSum)) (tcMs + dsMs)))
                pure ModuleFront { mfSummary    = modSum
                                 , mfHscEnv     = hscEnv
                                 , mfTcGblEnv   = tcGblEnv
                                 , mfPackageImports = packageRoots
                                 , mfDesugared  = desugared
                                 , mfReferencedModules = captureBindingModuleReferences (mg_binds desugared)
                                 , mfQuasiQuoteUse = quasiQuoteUse
                                 , mfHasDependentFiles = not (null dependentFiles) }
              simplifyFront mf = do
                liftIO (modifyIORef' backCountRef (+ 1))
                (simplified, coreMs) <- timeSection $
                  timeDetailPhase timing "deferred_simplify" (moduleNameString (ms_mod_name (mfSummary mf))) $
                    liftIO $ do
                      captureSourceDependenciesFor (mfHscEnv mf) (mfDesugared mf)
                      traceNativeUses "deferred.before_simplify"
                        (mg_module (mfDesugared mf)) (mg_binds (mfDesugared mf))
                      plugins <- readIORef (tcg_th_coreplugins (mfTcGblEnv mf))
                      hscSimplify (mfHscEnv mf) plugins (mfDesugared mf)
                liftIO (traceNativeUses "deferred.after_simplify" (mg_module simplified) (mg_binds simplified))
                liftIO (modifyIORef' loweringMsRef (+ coreMs))
                liftIO (modifyIORef' c2cMsRef (+ coreMs))
                liftIO (modifyIORef' moduleMsRef
                          (Map.insertWith (+) (moduleNameString (ms_mod_name (mfSummary mf))) coreMs))
                liftIO (reuseEvent FinalizedCore ReuseWork Absent (mfSummary mf))
                bindingFacts <- liftIO $ evaluate (captureSourceBindingFacts (mg_binds simplified))
                output <- liftIO $ evaluate (ModuleOutput (mg_module simplified) bindingFacts)
                pure (simplified, output)
              finalizePrivate summary = do
                current <- getSession
                setSession (canonicalEnvironment current summary)
                beforeModule CheckedModuleFrontend summary
                front <- compileFront summary
                (simplified,output) <- simplifyFront front
                (driver,tidyMs) <- timeSection $ liftIO $
                  tidyPrivateDriver targetOwner (mfHscEnv front) simplified
                liftIO $ do
                  let name = moduleNameString (ms_mod_name summary)
                      guts = privateDriverGuts driver
                  traceNativeUses "deferred.after_tidy" targetOwner (cg_binds guts)
                  modifyIORef' loweringMsRef (+ tidyMs)
                  modifyIORef' moduleMsRef (Map.insertWith (+) name tidyMs)
                  facts <- frontFacts front
                  pure (PrivateCompletion (mfSummary front) facts output driver)
              acquireFinalized siteEnvironment loaded = do
                current <- getSession
                known <- liftIO (readIORef preparedSiblingsRef)
                liftIO (acquireFrozen siteEnvironment current known loaded)
              -- A declaration uses a generated checking template but publishes
              -- an importable original. Only the driver has transient code.
              sourcePreparation owner
                | owner == targetOwner
                , let purpose = pvPurpose completedVariant
                , isJust (generatedRecipe purpose)
                , originalPurpose purpose /= OriginalDeclarationCompile = GeneratedDriver
                | otherwise = ReusableHome
              acquireFrozen siteEnvironment current known loaded =
                withFrozenSource current known loaded $ \env location siblings original ->
                  acquireSourceModule (sourcePreparation (ms_mod (loadedSummary loaded)))
                    siteEnvironment env location siblings original
              withFrozenSource :: HscEnv -> Map.Map String Id -> LoadedModule
                -> (HscEnv -> ModLocation -> Map.Map String Id -> FinalizedModule -> IO a) -> IO a
              withFrozenSource current known loaded use =
                let summary = canonicalSummary (loadedSummary loaded)
                    env = (scopeRetainedSummaryHscEnv summary current)
                      { hsc_logger = loweringLogger }
                    original = loadedFinalized loaded
                    siblings = Map.union known (resolvePreparedInterfaceSiblings env)
                in use env (ms_location summary) siblings original
              finalizeCurrent interfaceUse summary = do
                captured <- liftIO (atomicModifyIORef' loadedModulesRef (\known ->
                  (Map.delete (ms_mod summary) known, Map.lookup (ms_mod summary) known)))
                case captured of
                  Just loaded -> pure loaded
                  Nothing -> do
                    required <- liftIO (readIORef requiredLoadedOwnersRef)
                    when (ms_mod summary `Set.member` required) $
                      liftIO (throwIO MissingLoadedFinalization)
                    front <- compileFront summary
                    (simplified,output) <- simplifyFront front
                    liftIO (reuseEvent Interface ReuseWork Absent summary)
                    (interfaceMs,finalized) <- registerPreparedInterface timing requestIdentity MemoMiss
                      interfaceUse front simplified
                    liftIO $ recordInterface summary (Just interfaceMs)
                    facts <- liftIO (frontFacts front)
                    pure (freshLoadedModule (mfSummary front) facts output
                      finalized)
              rememberFinalized loaded = liftIO (publishLoadedFinalization loaded)
              observeCandidate modSum candidate = measureGhc PassiveObservation $ do
                liftIO $ recordPhaseWork $ \work -> work
                  {passiveCandidateObservations=passiveCandidateObservations work + 1}
                let name = ms_mod_name modSum
                hmi <- case lookupHpt (hsc_HPT certifiedEnv) name of
                  Just value -> pure value
                  Nothing -> liftIO $ ioError $ userError
                    "certified candidate interface absent during module loop"
                recordValidity modSum True
                when captureProducts $ liftIO $
                  modifyIORef' productInterfacesRef (Map.insert name (hm_iface hmi))
                pure (HydratedObservation modSum hmi candidate)
              observeCanonical modSum canonical = measureGhc PassiveObservation $ do
                liftIO $ recordPhaseWork $ \work -> work
                  {passiveCanonicalObservations=passiveCanonicalObservations work + 1}
                recordValidity modSum True
                when captureProducts $ liftIO $
                  modifyIORef' productInterfacesRef (Map.insert (ms_mod_name modSum)
                    (hm_iface (canonicalOriginalHome canonical)))
                pure (CanonicalObservation modSum canonical)
              freezeSiblings env observations private = liftIO $ do
                forM_ observations $ \observation -> case observation of
                  LoadedObservation loaded ->
                    traceNativeUses "finalized.loaded" (ms_mod (loadedSummary loaded))
                      (cg_binds (finalizedTidyGuts (loadedFinalized loaded)))
                  CachedObservation summary entry ->
                    traceNativeUses "finalized.memo" (ms_mod summary)
                      (cg_binds (finalizedTidyGuts (payloadFinalized (gmePayload entry))))
                  HydratedObservation{} -> pure ()
                  CanonicalObservation{} -> pure ()
                let finalized = [product | observation <- observations
                      , product <- case observation of
                          LoadedObservation loaded -> [loadedFinalized loaded]
                          CachedObservation summary entry ->
                            [loadedFinalized (payloadLoaded summary (gmePayload entry))]
                          HydratedObservation{} -> []
                          CanonicalObservation{} -> []]
                identifiers <- fmap concat $ forM (Map.keys nativeOriginalInputs) $ \owner -> do
                  home <- maybe (throwIO (OriginalNativeHomeMissing owner)) pure
                    (lookupHpt (hsc_HPT env) (moduleName owner))
                  unless (mi_module (hm_iface home) == owner) $
                    throwIO (OriginalNativeInterfaceMismatch owner)
                  pure [identifier | identifier <- typeEnvIds (md_types (hm_details home))
                    , nameModule_maybe (idName identifier) == Just owner
                    , isNothing (nullaryWorkerConstructor identifier)]
                selected <- fmap catMaybes $ forM identifiers $ \identifier -> do
                  reference <- referenceForName (idName identifier)
                  pure ((\value -> (idName identifier,preparedRootIdentity identifier,value)) <$> reference)
                writeIORef worldNativeInputsRef (Map.fromList
                  [(name,(identity,WorldOriginalNativeInput reference)) | (name,identity,reference) <- selected])
                writeIORef preparedSiblingsRef (Map.unions (map resolvePreparedSiblings
                  ([cg_binds (finalizedTidyGuts product) | product <- finalized]
                  ++ [cg_binds (privateDriverGuts driver) | Just (PrivateCompletion _ _ _ driver) <- [private]])))
              acquirePreparationEnvironment observations private = do
                env <- getSession
                freezeSiblings env observations private
                siteEnvironment <- liftIO (resolvePreparedSiteEnvironment env)
                siblings <- liftIO (readIORef preparedSiblingsRef)
                let preparedNormallyReusable _ product' =
                      let body = productPrepared product'
                      in preparedSourcePreparation body == Just (sourcePreparation (pmModule body))
                        && preparedSiteDependenciesMatch siteEnvironment siblings body
                    preparedReusable entry product' = not bodyReuseDisabled
                      && preparedNormallyReusable entry product'
                selectedVersions <- liftIO (readIORef selectedVersionsRef)
                let selectProduct observation = case observation of
                      CachedObservation summary entry ->
                        let matching = Map.lookup (ms_mod summary) selectedVersions >>= \node ->
                              find (preparedNormallyReusable entry) (completedModuleProducts node)
                        in case matching of
                          Just product' -> CachedObservation summary (entry {gmePayload=ExecutableProduct product'})
                          Nothing -> observation
                      _ -> observation
                    selectedObservations = map selectProduct observations
                forM_ selectedObservations $ \observation -> case observation of
                  CachedObservation summary entry -> forM_ (payloadProduct (gmePayload entry)) $ \product' ->
                    when (preparedUsesSiteAuthority (productPrepared product')) $ liftIO $ do
                      let verifiable = preparedSiteDependenciesEquivalent (productPrepared product') (productPrepared product')
                          decision | not verifiable = ReuseDisabled
                                   | preparedNormallyReusable entry product' = ReuseHit
                                   | otherwise = ReuseMiss
                          reason | not verifiable = CacheDisabled
                                 | preparedNormallyReusable entry product' = Matched
                                 | otherwise = ChangedAuthority
                      reuseEvent SiteWitness decision reason summary
                  _ -> pure ()
                liftIO (emitReuseComplete timing reuseContext SiteWitness)
                pure (siteEnvironment,preparedNormallyReusable,preparedReusable,selectedObservations)
              acquireCompletion tasks = do
                env <- getSession
                let taskNames = Set.fromList (map fst tasks)
                    sourceOwners = Set.fromList
                      [ ms_mod summary | summary <- summaries
                      , ms_mod_name summary `Set.member` taskNames ]
                deferred <- liftIO (readIORef deferredSourcesRef)
                nativeInputs <- liftIO (availableNativeInputBasis env (Set.union sourceOwners (Map.keysSet deferred)))
                liftIO (writeIORef nativeInputBasisRef (Just nativeInputs))
                case completionFactoryFor selection of
                  Nothing -> pure (PreparedModuleObserver (\_ -> pure ()) (\_ -> pure ()))
                  Just factory -> do
                    interfaces <- liftIO (readIORef productInterfacesRef)
                    siblings <- liftIO (readIORef preparedSiblingsRef)
                    recovery <- liftIO (readIORef completionRecoveryRef)
                    acquiredCanonical <- liftIO (readIORef acquiredCanonicalOriginalsRef)
                    let jsonOrigins = case pvWorldCompletedDependencies completedVariant of
                          Just (WorldPrivateCompletion _ _ _ _ origins _) -> origins
                          Nothing -> Nothing
                        inputs = PreparedModuleCompletionInputs recovery sourceOwners siblings nativeInputs reuseContext selectedCanonicalInterfaces
                          acquiredCanonical jsonOrigins shippedSources
                    liftIO (factory (env {hsc_logger = loweringLogger}) interfaces
                      targetOwner (pvExactScope completedVariant) inputs)
              lowerTasks preparedNormallyReusable observer tasks = liftIO $ timePhase timing "prepared_graph" $ do
                let summariesByName = Map.fromList [(ms_mod_name summary,summary) | summary <- summaries]
                    lower attempt input = do
                      forM_ (Map.lookup (fst input) summariesByName) $ \summary -> case snd input of
                        ReadyPreparedModule _ -> reuseEvent PreparedBody ReuseHit Matched summary
                        CanonicalPreparedModule reuse _ -> case reuse of
                          PreparedBodyReused -> reuseEvent PreparedBody ReuseHit Matched summary
                          PreparedBodyMiss -> do
                            reuseEvent PreparedBody ReuseMiss Recovery summary
                            reuseEvent PreparedBody ReuseWork Recovery summary
                          PreparedBodyDisabled -> do
                            reuseEvent PreparedBody ReuseDisabled CacheDisabled summary
                            reuseEvent PreparedBody ReuseWork CacheDisabled summary
                        PendingPreparedModule _ -> do
                          -- Each task's actual cache refusal is determined by
                          -- the frozen typed site witness or executable closure.
                          cached <- Map.lookup (ms_mod_name summary) <$> readIORef memoRef
                          disabled <- Set.member (ms_mod summary) <$> readIORef disabledPreparedOwnersRef
                          let reason | disabled = CacheDisabled
                                     | otherwise = case cached >>= payloadProduct . gmePayload of
                                         Just product' | Just entry <- cached
                                           , not (preparedNormallyReusable entry product') -> ChangedAuthority
                                         Just _ -> ChangedDependency
                                         Nothing -> Absent
                          reuseEvent PreparedBody (if disabled then ReuseDisabled else ReuseMiss) reason summary
                          reuseEvent PreparedBody ReuseWork reason summary
                      let action = case snd input of
                            ReadyPreparedModule prepared -> pure prepared
                            PendingPreparedModule task -> runPreparedModuleTask task
                            CanonicalPreparedModule _ task -> runPreparedModuleTask task
                      prepared <- case Map.lookup (fst input) summariesByName of
                        Nothing -> action
                        Just summary -> timeTaskDetailPhase timing "prepared_graph" "prepared_stg_task_service"
                          (Just reuseContext) (Just attempt)
                          (TaskOwner (ms_mod summary) (Just (show (ms_hs_hash summary))) Nothing WholeModuleTask)
                          action
                      observePreparedModule observer prepared
                      pure prepared
                    lowerWith executor = runCompilerTasksWithAttempt executor lower
                      (\_ prepared -> completedPreparedModule observer prepared) tasks
                case executorFor selection of
                  Just executor -> lowerWith executor
                  Nothing -> withCompilerExecutor (const (pure ())) executionGrant lowerWith >>= finishCompletion
          canonicalEnvironmentForTasks <- getSession
          canonicalRecovery <- liftIO (readIORef completionRecoveryRef)
          canonicalPrepare <- liftIO $ case canonicalOriginalInputs of
            Nothing -> pure Nothing
            Just inputs -> do
              cache <- maybe newPreparedBodyCache (pure . compilerPreparedBodies) canonicalRecovery
              Just <$> newPreparedCanonicalModuleTaskPreparer canonicalEnvironmentForTasks cache inputs
                (\receiver version -> case canonicalRecovery of
                  Nothing -> pure IndependentOriginal
                  Just recovery -> cycleCanonicalRecovery cycleState receiver recovery version)
          let prepareCanonical summary input = do
                prepare <- maybe (liftIO (throwIO WorldCellCorrupt)) pure canonicalPrepare
                siblings <- liftIO (readIORef preparedSiblingsRef)
                result <- liftIO (prepare siblings (ms_mod summary))
                (admitted,reuse,task) <- maybe (liftIO (throwIO CandidateCoreMissing)) pure result
                unless (admittedOriginalProof admitted == canonicalOriginalProof input)
                  (liftIO (throwIO CandidateOriginalOwnerMismatch))
                liftIO (modifyIORef' acquiredCanonicalOriginalsRef (Map.insert (ms_mod summary) admitted))
                -- The selected input fixes metadata; the completed task owns
                -- executable preparation under the current site witness.
                pure (ms_mod_name summary,CanonicalPreparedModule reuse task)
              loadedCanonical summary input = do
                admitted <- liftIO (Map.lookup (ms_mod summary) <$> readIORef acquiredCanonicalOriginalsRef)
                  >>= maybe (liftIO (throwIO WorldCellCorrupt)) pure
                let finalized = admittedOriginalModule admitted
                    guts = finalizedTidyGuts finalized
                facts <- liftIO $ evaluate (captureModuleFacts
                  (captureBindingModuleReferences (cg_binds guts))
                  (canonicalOriginalPackages input) False NoQuasiQuotes)
                bindingFacts <- liftIO $ evaluate (captureBindingFacts (cg_binds guts))
                output <- liftIO $ evaluate (ModuleOutput (ms_mod summary) bindingFacts)
                pure (LoadedModule summary facts output (ReusedCanonical admitted))
          let durableSummaries = [(summary,homeInterfaceUse summary consumers)
                | (summary,consumers) <- zip summaries (homeInterfaceConsumers summaries)
                , not privateTarget || ms_mod summary /= targetOwner]
              interfaceUses = map snd durableSummaries
              observeFinalized (settled,reuses,previous) (modSum,interfaceUse) = do
                let next observation = pure (False,reuses,observation:previous)
                case Map.lookup (ms_mod_name modSum) acceptedCandidates of
                  Just candidate -> do
                    observation <- observeCandidate modSum candidate
                    case bodyTier of
                      OptimizeEveryModule -> recordExecutableValidity modSum True
                      OptimizeCoreReachable -> pure ()
                    next observation
                  Nothing | Just canonical <- canonicalOriginalFor modSum ->
                    observeCanonical modSum canonical >>= next
                  Nothing -> do
                    let published = shareCheckedRoster && ms_mod_name modSum /= targetName
                          && ms_mod modSum `Map.member` cachedOnly
                        reuse = settled && published
                    unless reuse (beforeModule CheckedModuleFrontend modSum)
                    cached <- lookupValidMemo modSum
                    case cached of
                      Just entry | interfaceReady interfaceUse modSum entry -> do
                        recordValidity modSum True
                        -- cachedOnly was installed before the first checked
                        -- phase. A hit reads its unchanged payload and HPT.
                        unless published (rememberFinalized (payloadLoaded modSum (gmePayload entry)))
                        when (needsPreparedInterface interfaceUse) $
                          requireLoadedMemoHome modSum entry
                        pure (published,if reuse then reuses + 1 else reuses,CachedObservation modSum entry:previous)
                      _ -> do
                        when reuse (beforeModule CheckedModuleFrontend modSum)
                        recordValidity modSum False
                        loaded <- finalizeCurrent interfaceUse modSum
                        rememberFinalized loaded
                        next (LoadedObservation loaded)
          (rosterReuses,finalizedObservations) <- case directDriver of
            Just (support,_) | privateTarget -> do
              setSession beforeLoad
              -- Preserve canonical observation accounting and optional
              -- interface capture without replaying a frontend per HOME.
              liftIO $ do
                recordPhaseWork $ \work -> work
                  {passiveCanonicalObservations=passiveCanonicalObservations work + Map.size canonicalHomes}
                when captureProducts $ modifyIORef' productInterfacesRef
                  (Map.union (Map.mapKeys moduleName (Map.map hm_iface canonicalHomes)))
              pure (fromIntegral (Map.size validatedMemo),support)
            Just (support,driver) -> do
              setSession (canonicalEnvironment beforeLoad driver)
              beforeModule CheckedModuleFrontend driver
              loaded <- finalizeCurrent (homeInterfaceUse driver Map.empty) driver
              rememberFinalized loaded
              pure (fromIntegral (length support),support ++ [LoadedObservation loaded])
            Nothing -> do
              (_,reuses,observed) <- foldM observeFinalized (False,0,[]) durableSummaries
              pure (reuses,reverse observed)
          private <- traverse finalizePrivate privateSummary
          liftIO (emitCount timing "checked_memo_roster_reuses" rosterReuses)
          (observations, results, preparedModules, mReachable) <- case bodyTier of
            OptimizeEveryModule -> do
              (siteEnvironment,preparedNormallyReusable,preparedReusable,observations') <- acquirePreparationEnvironment finalizedObservations private
              tasks <- case preparation of
                CheckOnly -> pure []
                PrepareStg -> fmap catMaybes $ forM observations' $ \observation -> do
                  let name = ms_mod_name (observationSummary observation)
                  case observation of
                    HydratedObservation{} -> pure Nothing
                    CanonicalObservation summary input
                      | nativeCanonical summary -> pure Nothing
                      | otherwise -> Just <$> prepareCanonical summary input
                    CachedObservation summary entry -> case payloadProduct (gmePayload entry) of
                      Just product' | preparedReusable entry product' -> do
                        recordExecutableValidity summary True
                        pure (Just (name, ReadyPreparedModule (productPrepared product')))
                      _ -> do
                        when bodyReuseDisabled $ forM_ (payloadProduct (gmePayload entry)) $ \product' ->
                          when (preparedNormallyReusable entry product') $ liftIO $
                            modifyIORef' disabledPreparedOwnersRef (Set.insert (ms_mod summary))
                        recordExecutableValidity summary False
                        liftIO (modifyIORef' preparedCountRef (+ 1))
                        task <- acquireFinalized siteEnvironment (payloadLoaded summary (gmePayload entry))
                        pure (Just (name, PendingPreparedModule task))
                    LoadedObservation loaded -> do
                      recordExecutableValidity (loadedSummary loaded) False
                      liftIO (modifyIORef' preparedCountRef (+ 1))
                      task <- acquireFinalized siteEnvironment loaded
                      pure (Just (name, PendingPreparedModule task))
              completed <- acquireCompletion tasks
              preparedResults <- lowerTasks preparedNormallyReusable completed tasks
              let preparedByName = Map.fromList (zip (map fst tasks) preparedResults)
                  collectPrepared loaded = do
                    let summary = loadedSummary loaded
                        output = loadedOutput loaded
                        finalized = loadedFinalized loaded
                        prepared = Map.lookup (ms_mod_name summary) preparedByName
                    moduleProduct <- requireProduct loaded prepared
                    liftIO (modifyIORef' memoRef
                      (Map.insert (ms_mod_name summary) (GutsMemoEntry
                        (memoValidity summary finalized)
                        (ExecutableProduct moduleProduct) requestIdentity
                        (memoDiagnosticWitnesses summary))))
                    pure (Just output, prepared)
              pairs <- forM observations' $ \observation -> case observation of
                HydratedObservation{} -> pure (Nothing, Nothing)
                CanonicalObservation summary input
                  | nativeCanonical summary -> pure (Nothing,Nothing)
                  | otherwise -> loadedCanonical summary input >>= collectPrepared
                CachedObservation summary entry -> collectPrepared (payloadLoaded summary (gmePayload entry))
                LoadedObservation loaded -> collectPrepared loaded
              pure (observations', [output | (Just output, _) <- pairs],
                    [prepared | (_, Just prepared) <- pairs], Nothing)
            OptimizeCoreReachable -> do
              -- Sibling identities precede lowering even for native cycles.
              (siteEnvironment,preparedNormallyReusable,preparedReusable,observations') <- acquirePreparationEnvironment finalizedObservations private
              facts <- liftIO (mapM observationFacts observations')
              decoder <- liftIO $ case pvWorldSources completedVariant of
                Just inputs -> pure (worldIfaceDecoder (wsibOwner inputs))
                Nothing -> newRequestIfaceDecoder
              quoteObservations <- liftIO (mapM (observationBashQuoteInterface decoder certifiedEnv selectedCanonicalInterfaces) observations')
              -- Core references and reexports constrain reuse even for a
              -- World stage whose native work is discovered after lowering.
              forceValidationOnly <- liftIO (lookupEnv "TIDEPOOL_TEST_FORCE_VALIDATION_ONLY")
              let quoteDependencies = bashQuoteProducerDependencies targetOwner (catMaybes quoteObservations)
                  referencesByMod = Map.fromList
                    [ (ms_mod_name (observationSummary observation), Set.fromList
                        [moduleName owner | owner <- Set.toList (Set.unions
                          [ moduleFactReferences fact
                          , Set.fromList [owner | name <- concatMap availNames (mi_exports (observationInterface observation))
                              , Just owner <- [nameModule_maybe name]]
                          , Map.findWithDefault Set.empty (ms_mod (observationSummary observation)) quoteDependencies ])
                          , isHomeUnit (hsc_home_unit certifiedEnv) (moduleUnit owner)])
                    | (observation, fact) <- zip observations' facts ]
                  -- Source validity still covers all imports. Prepared reuse
                  -- additionally needs the defining home bodies referenced by
                  -- the Core graph, including dictionaries
                  -- and names reached through reexports. Compile-time and type-only
                  -- imports need their canonical facts, but no prepared body.
                  -- Freeze reuse before tasks run. A native reference cycle
                  -- may be reusable as a whole; source boot/TH scheduling stays
                  -- with GHC. Removing locally invalid owners to a fixed point
                  -- prevents task completion order from deciding validity.
                  locallyReusable = Set.fromList
                    [ ms_mod_name (observationSummary observation)
                    | (observation, interfaceUse) <- zip observations' interfaceUses
                    , case observation of
                        HydratedObservation{} -> True
                        CachedObservation summary entry ->
                          case payloadProduct (gmePayload entry) of
                            Just product' -> preparedNormallyReusable entry product'
                              && interfaceReady interfaceUse summary entry
                            Nothing -> False
                        LoadedObservation{} -> False
                        -- The original fixes dependency identity; its body is
                        -- still acquired independently when actually reached.
                        CanonicalObservation{} -> True ]
                  -- A reexport can remain interface-only forever. Its validated
                  -- source version satisfies the dependency check, while a
                  -- body hit still requires this owner's own site-checked STG.
                  validatedOnly = Set.fromList
                    [ ms_mod_name summary
                    | (CachedObservation summary entry, interfaceUse) <- zip observations' interfaceUses
                    , demandDriven
                    , isNothing (payloadProduct (gmePayload entry))
                    , interfaceReady interfaceUse summary entry ]
                  validDependencies = dependencyClosedReuse referencesByMod (Set.union locallyReusable validatedOnly)
                  normalReusableOwners = Set.intersection locallyReusable validDependencies
                  reusableOwners
                    | bodyReuseDisabled = Set.fromList
                        [ms_mod_name (observationSummary observation) | observation@HydratedObservation{} <- observations']
                    | otherwise = normalReusableOwners
                  executableDepsValid modSum = pure $ case
                      Map.lookup (ms_mod_name modSum) referencesByMod of
                    Nothing -> False
                    Just referenced -> Set.delete (ms_mod_name modSum) referenced
                      `Set.isSubsetOf` (if bodyReuseDisabled then reusableOwners else validDependencies)
                  -- A World stage has an Original worklist after typed captures
                  -- and predecessor selection. Only the scaffold is compulsory.
                  demandDriven = closedWorldCellPurpose (pvPurpose completedVariant)
                  reachableMods0
                    | demandDriven = Set.singleton targetModName'
                    | otherwise = reachableModuleClosure targetModName' referencesByMod
                  -- A focused fault-injection test can omit one real reachable
                  -- owner from STG preparation without changing its finalization.
                  reachableMods = case forceValidationOnly of
                    Just m  -> Set.delete (mkModuleName m) reachableMods0
                    Nothing -> reachableMods0
              when demandDriven $ do
                frozen <- getSession
                siblings <- liftIO (readIORef preparedSiblingsRef)
                let recipe observation = do
                      let summary = observationSummary observation
                          owner = ms_mod summary
                          name = ms_mod_name summary
                          deferred loaded validity whole =
                            DeferredSourceBody validity whole $ \cache sharing receipt ->
                              withFrozenSource frozen siblings loaded $ \env location imported original -> do
                                source <- case receipt of
                                  Nothing -> pure (FreshSource original)
                                  Just live | sameFinalizedInterfaceOwner original (liveFinalization live) ->
                                    pure (PublishedSource live)
                                  _ -> throwIO WorldCellCorrupt
                                prepareSourceHome siteEnvironment env location imported cache sharing source
                          fresh loaded = deferred loaded (memoValidity summary (loadedFinalized loaded)) $
                            PrepareSourceBody
                            (if bodyReuseDisabled && name `Set.member` normalReusableOwners then PreparedBodyDisabled else PreparedBodyMiss)
                            (acquireFrozen siteEnvironment frozen siblings loaded)
                      when (name `Set.member` reachableMods || Just (moduleNameString name) == forceValidationOnly) Nothing
                      body <- case observation of
                        LoadedObservation loaded -> Just (fresh loaded)
                        CachedObservation _ entry
                          | name `Set.member` reusableOwners
                          , Just product' <- payloadProduct (gmePayload entry) ->
                              Just (deferred (payloadLoaded summary (gmePayload entry)) (gmeValidity entry)
                                (ReusableSourceBody (productPrepared product')))
                          | otherwise -> Just (fresh (payloadLoaded summary (gmePayload entry)))
                        HydratedObservation{} -> Nothing
                        CanonicalObservation{} -> Nothing
                      pure (owner,body)
                liftIO (writeIORef deferredSourcesRef (Map.fromList (mapMaybe recipe observations')))
              -- All live Session work finishes before independent lowering.
              -- Frozen reuse and reachability select exactly the required jobs.
              supportTasks <- case preparation of
                CheckOnly -> pure []
                PrepareStg -> fmap catMaybes $ forM observations' $ \observation -> do
                  let summary = observationSummary observation
                      name = ms_mod_name summary
                  if name `Set.notMember` reachableMods then pure Nothing
                    else case observation of
                      HydratedObservation{} -> pure Nothing
                      CanonicalObservation canonicalSummary input
                        | nativeCanonical canonicalSummary -> pure Nothing
                        | otherwise -> Just <$> prepareCanonical canonicalSummary input
                      CachedObservation _ entry | name `Set.member` reusableOwners ->
                        case payloadProduct (gmePayload entry) of
                          Just product' -> pure (Just (name, ReadyPreparedModule (productPrepared product')))
                          Nothing -> liftIO (ioError (userError "reused executable product is absent"))
                      LoadedObservation loaded -> do
                        liftIO (modifyIORef' preparedCountRef (+ 1))
                        task <- acquireFinalized siteEnvironment loaded
                        pure (Just (name, PendingPreparedModule task))
                      CachedObservation _ entry -> do
                        when (bodyReuseDisabled && name `Set.member` normalReusableOwners) $ liftIO $
                          modifyIORef' disabledPreparedOwnersRef (Set.insert (ms_mod summary))
                        liftIO (modifyIORef' preparedCountRef (+ 1))
                        task <- acquireFinalized siteEnvironment (payloadLoaded summary (gmePayload entry))
                        pure (Just (name, PendingPreparedModule task))
              privateTasks <- forM (maybe [] pure private) $ \(PrivateCompletion summary _ _ driver) -> do
                unless (ms_mod_name summary `Set.member` reachableMods) (liftIO (throwIO WorldCellCorrupt))
                current <- getSession
                known <- liftIO (readIORef preparedSiblingsRef)
                let env = (scopeRetainedSummaryHscEnv summary current) {hsc_logger=loweringLogger}
                    siblings = Map.union known (resolvePreparedInterfaceSiblings env)
                liftIO (modifyIORef' preparedCountRef (+ 1))
                task <- liftIO (acquirePrivateDriver siteEnvironment env (ms_location summary) siblings driver)
                pure (ms_mod_name summary, PendingPreparedModule task)
              let tasks = supportTasks ++ privateTasks
              completed <- acquireCompletion tasks
              preparedResults <- lowerTasks preparedNormallyReusable completed tasks
              let preparedByName = Map.fromList (zip (map fst tasks) preparedResults)
                  prepareReachable loaded = case preparation of
                    CheckOnly -> pure Nothing
                    PrepareStg -> case Map.lookup (ms_mod_name (loadedSummary loaded)) preparedByName of
                      Just prepared -> pure (Just prepared)
                      Nothing -> liftIO (ioError (userError "selected prepared module task is absent"))
                  rememberExecutable loaded prepared = do
                    let modSum = loadedSummary loaded
                        finalized = loadedFinalized loaded
                    moduleProduct <- requireProduct loaded prepared
                    liftIO (modifyIORef' memoRef
                      (Map.insert (ms_mod_name modSum)
                        (GutsMemoEntry
                          (memoValidity modSum finalized)
                          (ExecutableProduct moduleProduct)
                          requestIdentity
                          (memoDiagnosticWitnesses modSum))))
                  compileReachable loaded = do
                    rememberFinalized loaded
                    let r = loadedOutput loaded
                    prepared <- prepareReachable loaded
                    rememberExecutable loaded prepared
                    pure [(r, prepared)]
                  validationOnly loaded moduleFacts = do
                    let modSum = loadedSummary loaded
                    liftIO (modifyIORef' memoRef
                      (Map.insert (ms_mod_name modSum)
                        (GutsMemoEntry
                          (memoValidity modSum (loadedFinalized loaded))
                          (ValidationOnly moduleFacts (loadedOutput loaded) (loadedAcquisition loaded))
                          requestIdentity
                          (memoDiagnosticWitnesses modSum))))
              rs <- fmap concat $ forM (zip3 observations' facts interfaceUses) $ \(observation, moduleFacts, interfaceUse) -> do
                let modSum = observationSummary observation
                depsExecutable <- executableDepsValid modSum
                -- Source facts were validated in the first pass. Executable
                -- reuse also requires the exact dependency bodies and interfaces
                -- seen when this entry was prepared.
                recordExecutableValidity modSum False
                if ms_mod_name modSum `Set.member` reachableMods
                  then case observation of
                    -- Reuse a prepared body only with its current dependency
                    -- bodies and the canonical interface admitted above.
                    CachedObservation _ entry
                      | depsExecutable
                      , Just moduleProduct <- payloadProduct (gmePayload entry)
                      , preparedReusable entry moduleProduct
                      , interfaceReady interfaceUse modSum entry -> do
                        recordExecutableValidity modSum True
                        when captureProducts $ liftIO $
                          modifyIORef' productInterfacesRef (Map.insert (ms_mod_name modSum)
                            (hm_iface (finalizedHomeModInfo (productFinalized moduleProduct))))
                        when (needsPreparedInterface interfaceUse) $
                          requireLoadedMemoHome modSum entry
                        pure [(productOutput moduleProduct, Just (productPrepared moduleProduct))]
                    CachedObservation _ entry -> do
                      let reason
                            | not depsExecutable = "dependency-executable-regenerated"
                            | isNothing (payloadProduct (gmePayload entry)) =
                                "validation-only-promoted"
                            | Just product' <- payloadProduct (gmePayload entry)
                            , not (preparedReusable entry product') = "site-authority-request-changed"
                            | otherwise = "required-interface-not-retained"
                      memoMiss modSum reason
                      memoMissTrace modSum reason (Just entry)
                      compileReachable (payloadLoaded modSum (gmePayload entry))
                    LoadedObservation loaded -> compileReachable loaded
                    CanonicalObservation summary input
                      | nativeCanonical summary -> recordExecutableValidity summary True >> pure []
                      | otherwise -> do
                          loaded <- loadedCanonical summary input
                          compileReachable loaded
                    HydratedObservation _ _ _ -> do
                      recordExecutableValidity modSum True
                      pure []
                  -- Keep an existing executable only while its dependencies
                  -- and required interface still match. An unreachable source
                  -- needs validation facts, so preparing a new body here would
                  -- run compiler actions without contributing to this request.
                  else case observation of
                    CachedObservation _ entry
                      | depsExecutable
                      , Just moduleProduct <- payloadProduct (gmePayload entry)
                      , preparedReusable entry moduleProduct
                      , interfaceReady interfaceUse modSum entry -> do
                        recordExecutableValidity modSum True
                        when (needsPreparedInterface interfaceUse) $
                          requireLoadedMemoHome modSum entry
                        pure []
                    -- The selected entry already owns these checked facts.
                    -- Keep its capture and defer promotion to actual body demand.
                    CachedObservation _ entry
                      | demandDriven, ValidationOnly{} <- gmePayload entry -> pure []
                      | otherwise -> validationOnly (payloadLoaded modSum (gmePayload entry)) moduleFacts >> pure []
                    LoadedObservation loaded -> validationOnly loaded moduleFacts >> pure []
                    CanonicalObservation{} -> pure []
                    HydratedObservation _ _ _ -> do
                      recordExecutableValidity modSum True
                      pure []
              privateResults <- forM (maybe [] pure private) $ \(PrivateCompletion summary _ output _) -> do
                prepared <- maybe (liftIO (throwIO WorldCellCorrupt)) pure
                  (Map.lookup (ms_mod_name summary) preparedByName)
                pure (output,Just prepared)
              let merged = rs ++ privateResults
              pure (observations', map fst merged, [p | (_, Just p) <- merged], Just reachableMods)
          totalTcMs   <- liftIO (readIORef tcMsRef)
          totalLoweringMs <- liftIO (readIORef loweringMsRef)
          liftIO (emitPhase timing "typecheck" totalTcMs)
          liftIO (emitPhase timing "lowering" totalLoweringMs)
          summaryT1 <- monotonicTime
          liftIO $ do
            frontCount <- readIORef frontCountRef
            backCount <- readIORef backCountRef
            moduleTimes <- readIORef moduleMsRef
            interfaceTotal <- readIORef interfaceMsRef
            moduleInterfaces <- readIORef moduleInterfaceMsRef
            let topModules = take 3 (sortOn (negate . snd) (Map.toList moduleTimes))
                topInterfaces = take 3 (sortOn (negate . snd) (Map.toList moduleInterfaces))
            emitPhase timing "module_interface" interfaceTotal
            emitCompileSummary (length summaries) (elapsedMs sessionT0 summaryT1)
              totalTcMs totalLoweringMs interfaceTotal frontCount backCount (Map.size moduleInterfaces) topModules topInterfaces
            emitModuleTiming timing (sortOn (negate . snd) (Map.toList moduleTimes))
              (sortOn (negate . snd) (Map.toList moduleInterfaces))
          -- These sums cover only deferred GHC passes. Canonical load passes
          -- have their own detail spans, and parallel detail wall time overlaps.
          liftIO $ do
            readIORef dsMsRef >>= emitPhase timing "deferred_desugar"
            readIORef c2cMsRef >>= emitPhase timing "deferred_simplify"
          case mReachable of
            Just reachableMods | timing -> liftIO $ do
              totalDsMs  <- readIORef dsMsRef
              totalC2cMs <- readIORef c2cMsRef
              frontCount <- readIORef frontCountRef
              backCount <- readIORef backCountRef
              preparedCount <- readIORef preparedCountRef
              let allModNames = map ms_mod_name summaries
                  moduleCount = length allModNames
                  reachableCount = Set.size reachableMods
                  validationOnly = [ moduleNameString m | m <- allModNames, not (m `Set.member` reachableMods) ]
              compilerDiagnostic $
                "e6-tier modules=" ++ show moduleCount
                ++ " reachable=" ++ show reachableCount
                ++ " desugar_ms=" ++ show totalDsMs
                ++ " core2core_ms=" ++ show totalC2cMs
                ++ " front_compiles=" ++ show frontCount
                ++ " core_compiles=" ++ show backCount
                ++ " prepared_compiles=" ++ show preparedCount
                ++ " validation_only=" ++ show validationOnly
                ++ " reachable_names=" ++ show (map moduleNameString (Set.toList reachableMods))
            _ -> pure ()
          timePhase timing "merge_barrier" $ beforeResultPhaseEnvironment plan NativeMergeBoundary
          measureGhc PipelineCompletion $ do
            -- Merge: dependency module bindings first, target module last
            let isTargetMod output =
                  moduleNameString (moduleName (moduleOutputModule output)) == targetModName
            (targetOutput, depOutputs) <-
              case filter isTargetMod results of
              (targetResult:_) ->
                return
                  ( targetResult
                  , [output | output <- results
                      , moduleOutputModule output /= moduleOutputModule targetResult]
                  )
              []      -> liftIO $ ioError $ userError $
                pvLabel completedVariant ++ ": target module '" ++ targetModName
                ++ "' not found among compiled modules: "
                ++ show (map (moduleNameString . moduleName . moduleOutputModule) results)
            targetCapture <- liftIO $
              requireTargetCapture (moduleOutputModule targetOutput) targetCaptureRef
            supportFacts <- liftIO (mapM observationFacts observations)
            let summaryFacts = zip (map observationSummary observations) supportFacts
                  ++ [(summary,facts) | Just (PrivateCompletion summary facts _ _) <- [private]]
            instanceOwners <- liftIO $ forM private $ \(PrivateCompletion _ _ _ driver) ->
              evaluate (privateDriverInstanceOwners driver)
            hscFinal0 <- getSession
            hscFinal <- liftIO (includeTypedSession hscFinal0)
            setSession hscFinal
            let bindingFacts = mergeBindingFacts
                  (map moduleOutputBindingFacts depOutputs ++ [moduleOutputBindingFacts targetOutput])
            targetEnvironment <- liftIO (readIORef targetEnvironmentRef) >>= maybe
              (liftIO (ioError (userError (pvLabel completedVariant ++ ": target frontend environment is absent")))) pure
            warnings <- liftIO (nub . reverse <$> readIORef warnRef)
            injectedBaseline <- liftIO (phaseInjectedSessionInterfaces plan)
            injectedTyped <- liftIO (readIORef typedSessionInterfacesRef)
            let pipelineResult = PipelineResult
                  { ownedPrBindingFacts = bindingFacts
                  , ownedPrHscEnv = (finalResultEnvironment hscFinal) {hsc_logger = loweringLogger}
                  , ownedPrInjectedSessionInterfaces = injectedBaseline
                  , ownedPrProducedSessionInterfaces = injectedTyped
                  , ownedPrCanonicalInterfaceAdmissions = selectedCanonicalInterfaces
                  , ownedPrShippedSources = shippedSources
                  , ownedPrCapturedType = targetCaptureDisplay targetCapture
                  , ownedPrCheckedBinderPins = targetCapturePins targetCapture
                  , ownedPrResultType   = targetCaptureResultType targetCapture
                  , ownedPrWarnings     = warnings
                  , ownedPrTargetRdrEnv = tcg_rdr_env targetEnvironment
                  , ownedPrTargetTcGblEnv = targetEnvironment
                  , ownedPrPrivateDriverInstanceOwners = instanceOwners
                  }
            dependencies <- liftIO $ measureCompilerTimingPhase workTiming CompletionEvidence $ do
              let facts = [(ms_mod_name summary,fact) | (summary,fact) <- summaryFacts]
              case (driverLayout,directDriver,worldSources) of
                (Just _,Just _,Just (WorldSourceSelection (WorldSourceBasis _ Nothing) _ _ _ _))
                  | maybe False plainWorldSources completedWorldSources -> do
                    let SourceGraphObservation _ observed mutable = sourceObservation
                        complete = dependencyComplete True True (map fst summaryFacts)
                          facts (dependencyResolutions observed)
                    unchanged <- revalidateDependencySources mutable
                    unless unchanged (throwIO InterfaceSourceObservationChanged)
                    emitCount timing "world.cell.extended_driver_sources" 1
                    pure observed {dependencyCacheSafe=complete,dependencySelectionComplete=complete}
                _ -> do
                  captured <- captureDependencySources provenance sourceCaptureGraph
                  dependencyEvidenceFor provenance hscFinal captured freshGraph facts
            productInterfaces <- liftIO (readIORef productInterfacesRef)
            finalizedModules <- liftIO (readIORef finalizedModulesRef)
            when privateTarget $ do
              unless (Map.notMember targetName productInterfaces
                  && Map.notMember targetName finalizedModules
                  && isNothing (lookupHpt (hsc_HPT hscFinal) targetName))
                (liftIO (throwIO WorldCellCorrupt))
              liftIO (emitCount timing "world.cell.private_drivers" 1)
            logger <- liftIO (readLogger "tidepool.compiler.finalized")
            when (loggerEnabled logger LogTrace) $ do
              let ownerTraces = finalizedOwnerTraces freshGraph sourceCaptureGraph observations
                    dependencies worldSources preparedModules
              forM_ (Map.elems finalizedModules) $ \finalized -> liftIO $ do
                let owner = mi_module (hm_iface (finalizedHomeModInfo finalized))
                    key = (unitString (moduleUnit owner), moduleNameString (moduleName owner))
                    (unit, name) = key
                    facts = Map.findWithDefault emptyFinalizedOwnerTrace key ownerTraces
                logTrace logger "finalized.owner"
                  [ ("owner", LogText (unit ++ ":" ++ name))
                  , ("fresh_graph", LogInteger (fromIntegral (finalizedOwnerFreshGraphCount facts)))
                  , ("source_capture_graph", LogInteger (fromIntegral (finalizedOwnerSourceCaptureCount facts)))
                  , ("fresh_paths", LogText (show (finalizedOwnerFreshPaths facts)))
                  , ("selected_world_source", LogBool (finalizedOwnerSelectedWorldSource facts))
                  , ("canonical_admission", LogBool (Map.member key selectedCanonicalInterfaces))
                  , ("validated_memo", LogBool (Map.member owner validatedMemo))
                  , ("observations", LogText (show (take 2 (finalizedOwnerObservations facts))))
                  , ("native_prepared", LogBool (finalizedOwnerNativePrepared facts))
                  , ("dependency_nodes", LogInteger (fromIntegral (finalizedOwnerDependencyNodes facts)))
                  , ("dependency_paths", LogText (show (finalizedOwnerDependencyPaths facts)))
                  , ("consumed_sources", LogInteger (fromIntegral (finalizedOwnerConsumedSources facts)))
                  ]
            let packageRoots = Map.union
                  (Map.fromList [(ms_mod_name summary, moduleFactPackageImports facts)
                    | (summary, facts) <- summaryFacts])
                  (Map.fromList [(ms_mod_name (loadedSummary loaded), moduleFactPackageImports (loadedFacts loaded))
                    | loaded <- Map.elems loadedModules])
            forM_ (Set.toAscList (Map.keysSet finalizedModules `Set.difference` Map.keysSet packageRoots)) $
              liftIO . throwIO . MissingFinalizedFacts
            pure (pipelineResult, preparedModules, dependencies, productInterfaces, finalizedModules, packageRoots)
    let compileChecked :: Bool -> Ghc (CheckedEnvironmentResult, [(ModuleName, ModuleFacts)])
        compileChecked retainPublicTarget = do
          -- Restore the full graph after any target deferral so checking sees
          -- every source instance, including dependencies loaded for TH.
          environment <- getSession
          when (isNothing (pvExactScope completedVariant)) $
            setSession environment { hsc_mod_graph = modGraphRaw }
          -- The list is topologically ordered, so only an unprocessed source
          -- module can consume an interface we build here. Completed modules no
          -- longer consult the HPT, while the returned target environment owns
          -- its types and reader scope directly.
          unless (Map.null loadedModules) $ do
            hydrated <- getSession
            liftIO (validateEnvironmentFamilies hydrated)
          checkedFactsRef <- liftIO (newIORef [])
          checked <- forM (zip summaries (homeInterfaceConsumers summaries)) $ \(summary, laterConsumers) -> do
            beforeModule CheckedModuleFrontend summary
            current <- getSession
            let isTarget = ms_mod_name summary == targetName
                loaded = lookupHpt (hsc_HPT current) (ms_mod_name summary)
            let sourceFacts = loadedFacts <$> Map.lookup (ms_mod summary) loadedModules
            case sourceFacts of
              Just facts -> do
                liftIO (modifyIORef' checkedFactsRef ((ms_mod_name summary, facts) :))
                when timing $ liftIO $ compilerDiagnostic $
                  (if ms_mod summary `Map.member` capturedModules
                    then "tidepool-checked-loaded-source module="
                    else "tidepool-checked-reused-source module=")
                    ++ moduleNameString (ms_mod_name summary)
                if isTarget
                  then do
                    tcg <- liftIO (readIORef targetEnvironmentRef) >>= maybe
                      (liftIO (ioError (userError "loaded checked target environment is absent"))) pure
                    pure (Just (tcg, capturedInspectionProbes tcg))
                  else pure Nothing
              Nothing -> if not isTarget && not (isNothing loaded)
                  && (isNothing (pvExactScope completedVariant) || ms_mod_name summary `Map.member` acceptedCandidates)
                then do
                  forM_ loaded $ \_ -> do
                    facts <- liftIO $ evaluate (hydratedModuleFacts
                      (maybe emptyPackageImports admittedCandidateRoots
                        (Map.lookup (ms_mod_name summary) acceptedCandidates)))
                    liftIO (modifyIORef' checkedFactsRef ((ms_mod_name summary, facts) :))
                  pure Nothing
                else do
                  liftIO $ compilerDiagnostic $
                    "tidepool-checked module=" ++ moduleNameString (ms_mod_name summary)
                      ++ " target=" ++ show isTarget
                  (tcg, quotes) <- timeDetailPhase timing "checked_typecheck"
                    (moduleNameString (ms_mod_name summary)) $ do
                      parsed <- if ms_mod summary == targetOwner then pure (matchedImportDriver matchedImports)
                        else parseModule summary
                      let quotes = classifyQuasiQuoteUse parsed
                      (transformed,importPrepared) <- liftIO $ if ms_mod summary == targetOwner
                        then do
                          checkedValues <- phaseCheckedValueImports plan
                          owned <- prepareImportAdmission completedVariant selectedCanonicalInterfaces targetName current summary checkedValues matchedImports
                          pure (preparedImportModule owned,Just owned)
                        else do
                          native <- nativeParsedModuleFor parsed >>= pvTransformParsed completedVariant (pvWorldSources completedVariant) selectedCanonicalInterfaces targetName current summary
                          pure (native,Nothing)
                      ((checkedEnvironment, _), warnings) <- liftIO $ withNativeTypecheckRecovery completedVariant targetName current summary parsed
                        (typecheckNativeModuleWithDiagnostics current transformed)
                      liftIO (recordImportFrontend targetImportFrontendRef importPrepared checkedEnvironment)
                      let flags = ms_hspp_opts summary
                      liftIO (printOrThrowDiagnostics (moduleDiagnosticLogger current summary)
                        (initPrintConfig flags) (initDiagOpts flags) warnings)
                      familyEnvironment <- getSession
                      liftIO (validateCompilationFamilies familyEnvironment checkedEnvironment)
                      pure (checkedEnvironment, quotes)
                  liftIO (reuseEvent SourceFrontend ReuseWork Absent summary)
                  let inspectionProbes = capturedInspectionProbes tcg
                      retainInterface reason = do
                        -- A later source module's normal home import resolves via
                        -- this HPT entry. A source-less Val interface injected before
                        -- a later module can also mention an earlier generated Lib
                        -- without importing it from source. SOURCE imports keep using
                        -- the boot iface installed by GHC's load phase, and no returned
                        -- metadata consumer reads the target back through HPT.
                        ambient <- getSession
                        let canonical = canonicalSummary summary
                            env = scopeRetainedSummaryHscEnv canonical ambient
                        details <- liftIO (mkBootModDetailsTc (hsc_logger env) tcg)
                        (iface, _ifaceMs) <- liftIO $ measureModuleInterface timing requestIdentity
                          (moduleNameString (ms_mod_name summary)) CheckedEnvironmentInterface HptMiss $
                            mkIfaceTc env Sf_None details canonical Nothing tcg
                        liftIO (reuseEvent Interface ReuseWork Absent summary)
                        let linkable
                              | retainPublicTarget && isTarget = emptyHomeModInfoLinkable
                              | otherwise = maybe emptyHomeModInfoLinkable hm_linkable
                                  (lookupHpt (hsc_HPT env) (ms_mod_name summary))
                            hmi = HomeModInfo (set_mi_extra_decls Nothing iface) details linkable
                        setSession (hscUpdateHPT (\hpt -> addToHpt hpt (ms_mod_name summary) hmi) ambient)
                        when timing $ liftIO $ compilerDiagnostic $
                          "tidepool-checked-interface-retained module="
                            ++ moduleNameString (ms_mod_name summary) ++ reason
                  dependentFiles <- liftIO (readIORef (tcg_dependent_files tcg))
                  facts <- liftIO $ evaluate (captureModuleFacts Set.empty emptyPackageImports
                    (not (null dependentFiles)) quotes)
                  liftIO (modifyIORef' checkedFactsRef ((ms_mod_name summary, facts) :))
                  if retainPublicTarget && isTarget
                    then retainInterface " reason=public-module-query"
                    else case homeInterfaceUse summary laterConsumers of
                      HomeInterfaceLeaf -> when timing $ liftIO $ compilerDiagnostic $
                        "tidepool-checked-interface-elided module="
                          ++ moduleNameString (ms_mod_name summary)
                          ++ " reason=no-later-home-importer"
                      HomeInterfaceNeededBy consumer ->
                        retainInterface (" consumer=" ++ moduleNameString consumer)
                      HomeInterfaceNeededForSessionInjection ->
                        retainInterface " reason=session-value-interface"
                  pure (if isTarget then Just (tcg, inspectionProbes) else Nothing)
          warnings <- liftIO (nub . reverse <$> readIORef warnRef)
          beforeResultPhaseEnvironment plan CheckedReceiptBoundary
          case [(tcg, probes) | Just (tcg, probes) <- checked] of
            [(tcg, probes)] -> do
              env <- getSession
              valid <- liftIO (revalidateAcceptedCandidates env (Map.elems acceptedCandidates))
              unless valid $ liftIO $ ioError $ userError
                "accepted metadata candidate changed before checked receipt"
              exactCompilation <- liftIO completeActualImports
              evidence <- if isJust exactCompilation then do
                captured <- liftIO (captureDependencySources provenance sourceCaptureGraph)
                checkedFacts <- liftIO (readIORef checkedFactsRef)
                Just <$> liftIO (dependencyEvidenceFor provenance env captured freshGraph checkedFacts)
                else pure Nothing
              forM_ exactCompilation $ \compilation -> forM_ evidence $ \observed ->
                liftIO (writeCheckedExactCompilation env compilation observed)
              let result = CheckedEnvironmentResult
                    { crHscEnv = finalResultEnvironment env
                    , crTargetTcGblEnv = tcg
                    , crTargetRdrEnv = tcg_rdr_env tcg
                    , crInspectionProbes = probes
                    , crResultType = foldr (<|>) Nothing [capturedBindingType name tcg | name <- pepResultBinders plan]
                    , crCheckedBinderPins = capturedCellBinderPins (finalResultEnvironment env) tcg
                    , crWarnings = map snd warnings
                    }
              facts <- liftIO (readIORef checkedFactsRef)
              pure (result,facts)
            _ -> liftIO $ ioError $ userError "metadata target missing from checked module graph"
    let finish :: PipelineSelection output -> Ghc output
        finish selected = case selected of
          PreparedStg -> do
            (result, modules, dependencies, productInterfaces, finalizedModules, packageRoots) <- compileExecutable
            exactCompilation <- liftIO completeActualImports
            capturedDependencies <- liftIO $ measureCompilerTimingPhase workTiming CompletionEvidence
              (preparedDependencies completedVariant dependencies exactCompilation)
            frozenSiblings <- liftIO (readIORef preparedSiblingsRef)
            deferredSources <- liftIO (readIORef deferredSourcesRef)
            acquiredCanonicalOriginals <- liftIO (readIORef acquiredCanonicalOriginalsRef)
            nativeInputs <- liftIO (readIORef nativeInputBasisRef) >>= maybe
              (liftIO (fail "prepared completion has no issued native input basis")) pure
            phaseWork <- liftIO (readIORef phaseWorkRef)
            pure PreparedPipelineResult
              { ownedPprPipelineResult = result
              , ownedPprModules = modules
              , ownedPprFrozenSiblings = frozenSiblings
              , ownedPprDeferredSources = deferredSources
              , ownedPprDependencies = capturedDependencies
              , ownedPprProductInterfaces = productInterfaces
              , ownedPprFinalizedModules = finalizedModules
              , ownedPprPackageSource = packageSource
              , ownedPprPackageImports = packageRoots
              , ownedPprNativeInputBasis = nativeInputs
              , ownedPprCandidateAdmissions = []
              , ownedPprReuseContext = reuseContext
              , ownedPprPhasePreparationWork = phaseWork
              , ownedPprCanonicalOriginalInputs = canonicalOriginalInputs
              , ownedPprAcquiredCanonicalOriginals = acquiredCanonicalOriginals
              }
          PreparedProducts _ -> do
            (result, modules, dependencies, productInterfaces, finalizedModules, packageRoots) <- compileExecutable
            valid <- liftIO $ measureCompilerTimingPhase workTiming CompletionAdmission $
              revalidateAcceptedCandidates (ownedPrHscEnv result) (Map.elems acceptedCandidates)
            when (not valid) $ liftIO $ ioError $ userError
              "accepted module candidate changed before artifact publication"
            exactCompilation <- liftIO completeActualImports
            capturedDependencies <- liftIO $ measureCompilerTimingPhase workTiming CompletionEvidence
              (preparedDependencies completedVariant dependencies exactCompilation)
            frozenSiblings <- liftIO (readIORef preparedSiblingsRef)
            deferredSources <- liftIO (readIORef deferredSourcesRef)
            acquiredCanonicalOriginals <- liftIO (readIORef acquiredCanonicalOriginalsRef)
            nativeInputs <- liftIO (readIORef nativeInputBasisRef) >>= maybe
              (liftIO (fail "prepared completion has no issued native input basis")) pure
            phaseWork <- liftIO (readIORef phaseWorkRef)
            pure PreparedPipelineResult
              { ownedPprPipelineResult = result
              , ownedPprModules = modules
              , ownedPprFrozenSiblings = frozenSiblings
              , ownedPprDeferredSources = deferredSources
              , ownedPprDependencies = capturedDependencies
              , ownedPprProductInterfaces = productInterfaces
              , ownedPprFinalizedModules = finalizedModules
              , ownedPprPackageSource = packageSource
              , ownedPprPackageImports = packageRoots
              , ownedPprNativeInputBasis = nativeInputs
              , ownedPprCandidateAdmissions = Map.elems acceptedCandidates
              , ownedPprReuseContext = reuseContext
              , ownedPprPhasePreparationWork = phaseWork
              , ownedPprCanonicalOriginalInputs = canonicalOriginalInputs
              , ownedPprAcquiredCanonicalOriginals = acquiredCanonicalOriginals
              }
          PreparedSegmentProducts _ candidatePath -> do
            products <- finish (PreparedProducts candidatePath)
            segment <- liftIO (readIORef targetTypedSegmentRef) >>= maybe
              (liftIO (throwIO MissingCaptureRoot)) pure
            pure (PreparedSegmentProductsResult products segment)
          CheckedEnvironment -> fst <$> compileChecked False
          CheckedEnvironmentProducts _ -> fst <$> compileChecked False
          CheckedPublicModule -> do
            (checked,facts) <- compileChecked True
            let environment = crHscEnv checked
                actualTarget = tcg_mod (crTargetTcGblEnv checked)
            home <- case lookupHpt (hsc_HPT environment) targetName of
              Just selected | mi_module (hm_iface selected) == actualTarget -> pure selected
              _ -> liftIO (fail "checked public module target interface is absent")
            captured <- liftIO (captureDependencySources provenance sourceCaptureGraph)
            evidence <- liftIO (dependencyEvidenceFor provenance environment captured freshGraph facts)
            unless (dependencyCacheSafe evidence && dependencySelectionComplete evidence)
              (liftIO (throwIO (WorldModulePolicyFailure path WorldUncapturedDependency)))
            pure (CheckedPublicModuleResult home (hsc_HPT environment) evidence (crWarnings checked))
          WithCompilerExecution _ _ inner -> finish inner
          WithPreparedModuleCompletion _ inner -> finish inner
          WithCompilerDependencyExchange _ inner -> finish inner
          WithTypedSegmentPreparation _ inner -> finish inner
    result <- finish selection
    liftIO $ do
      emitReuseComplete timing reuseContext SourceFrontend
      emitReuseComplete timing reuseContext Interface
      emitReuseComplete timing reuseContext FinalizedCore
      case preparation of
        PrepareStg -> pure ()
        CheckOnly -> emitCheckOnlyReuseApplicability timing reuseContext
    when usesInterpreter $ getSession >>= liftIO . recordCompilerInterpreter interpreterState selectedExecutables
    liftIO $ do
      work <- readIORef phaseWorkRef
      countCompilerWork workTiming PassiveCandidates (fromIntegral (passiveCandidateObservations work))
      countCompilerWork workTiming PassiveCanonicals (fromIntegral (passiveCanonicalObservations work))
      countCompilerWork workTiming CheckedPhasePreparations (fromIntegral (checkedPhasePreparations work))
      countCompilerWork workTiming MakePhasePreparations (fromIntegral (makePhasePreparations work))
    pure result) session

compilePurposeLabel :: CompilePurpose -> String
compilePurposeLabel purpose = case purpose of
  TypedSegmentCompile _ _ _ -> "typed_segment"
  GeneralCompile -> "general"
  InspectionTypeCompile -> "inspection_type"
  WorldObservationCompile -> "world_observation"
  CertifyHomeProductsCompile -> "certify_home_products"
  OriginalDeclarationCompile -> "original_declaration"
  WorldPlannedDeclarationCompile{} -> "world_original_declaration"
  WorldSegmentCompile -> "world_segment"
  HostActivationPreviewCompile{} -> "activation_preview"
  ExactScopeCompile inner _ -> compilePurposeLabel inner
  GeneratedScaffoldCompile _ inner -> compilePurposeLabel inner
  GeneratedInstanceCheck _ inner -> compilePurposeLabel inner

-- | Exact membership in the immutable World proves the label is absolute
-- and canonical. On a miss we still need to resolve aliases before deciding
-- whether the path is a captured source or a generated target.
withSummarySource :: SourceInputs -> FilePath -> (WS.WorldSource -> IO a) -> (FilePath -> IO a) -> IO a
withSummarySource (HeldInputs sources _) path held _
  | Just file <- WS.lookupSource sources path = held file
withSummarySource _ path _ resolve = makeAbsolute path >>= resolve . normalise

-- | Compare each source's fingerprint with GHC's downsweep fingerprint.
-- A missing source or mismatch makes the evidence incomplete.
captureDependencySources :: SourceInputs -> ModuleGraph -> IO ([DependencySource], Bool)
captureDependencySources inputs graph = do
  captured <- forM [summary | ModuleNode _ summary <- mgModSummaries' graph] $ \summary ->
    case ml_hs_file (ms_location summary) of
      Nothing -> pure (Nothing, False)
      Just source -> do
        let held file = pure (WS.sourceEvidence file,WS.sourceFingerprint file)
        -- GHC's summary fingerprint covers the source read during downsweep.
        -- Both hashes come from this same read, so no race can associate the
        -- compiler fingerprint for one version with SHA-256 for another.
        (evidence, fingerprint) <- withSummarySource inputs source held $ \absolute -> case inputs of
          DiskInputs -> sourceEvidenceWithFingerprint absolute
          HeldInputs sources generated -> case WS.lookupPath sources absolute of
            WS.Present file -> held file
            WS.Outside | Just target <- generated, capturedGeneratedScaffoldPath target == absolute ->
              case capturedResidentBody target of
                Just body -> pure (DependencySource absolute (artifactSha256 body),fingerprintByteString (artifactBytes body))
                Nothing -> sourceEvidenceWithFingerprint absolute
            _ -> throwIO InterfaceSourceObservationIncomplete
        pure (Just evidence, fingerprint == ms_hs_hash summary)
  let complete = all (\(item, matchesSummary) -> isJust item && matchesSummary) captured
      unique = Map.fromList
        [ (dependencySourcePath evidence, evidence)
        | (Just evidence, _) <- captured
        ]
  pure (map snd (Map.toAscList unique), complete)

-- Candidates narrow work only. The downsweep chooses every current import;
-- source bytes, negative home selections, GHC's own recompilation decision,
-- and every interface in a closed home dependency set must agree in this
-- transaction before any source module can be skipped.

candidateInputBody :: ModuleCandidate -> FilePath -> String -> Int -> IO ArtifactBytes
candidateInputBody candidate path sha bound = case candidateInputCustody candidate of
  Just custody -> do
    body <- capturedRequestInputToken custody path sha
    when (artifactLength body > bound) (fail "captured candidate input exceeds its consumer bound")
    pure body
  Nothing -> do
    bytes <- readFileAtMost path (bound + 1)
    when (BS.length bytes > bound) (fail "fresh candidate input exceeds its artifact bound")
    pure (captureArtifactBytes bytes)


data CandidateAdmissionReason
  = CandidateManifestDecode | CandidateMissingSummary | CandidateMissingNode
  | CandidateTarget | CandidateExactOwner | CandidateUnit
  | CandidateImportTuple | CandidateUntrackedExecution | CandidateExecutionBoot
  | CandidatePreprocessor | CandidateSourcePath | CandidateSourceRead
  | CandidateSourceSha | CandidateSummaryHash | CandidateNativeRead | CandidateNativeSha
  | CandidatePackageRead | CandidatePackageSelection | CandidateClosedHome
  | CandidateInterfaceRead | CandidateInterfaceTH | CandidateHydration | CandidateExecutionProof
  | CandidateCanonicalProof | CandidateNativeEvidence | CandidateProducerUnavailable | CandidateAccepted
  deriving (Eq, Ord, Show)

-- Keep the underlying refusal distinct from the coarse admission category.
-- Rendering is diagnostic only; candidate eligibility consumes this typed result.
data CandidateExecutionProofFailure
  = CandidateExecutionProducerMismatch String [(String, String)]
  | CandidateExecutionGraphBudget
  | CandidateExecutionReferenceBudget Int
  | CandidateExecutionSourceFailure ExecutionSourceFailure
  deriving (Eq, Show)

certifyModuleCandidates
  :: CycleInterfaceViews -> Word64 -> (HscEnv -> IO HscEnv) -> Maybe String -> Maybe ExactScope -> Set.Set ModuleName -> Maybe (Either String CapturedCandidateManifest) -> FilePath -> ModuleGraph -> ModuleName
  -> Ghc (Map.Map ModuleName AdmittedSourceCandidate)
certifyModuleCandidates interfaceViews requestIdentity forkContext expectedProducer exactScope sourceFreeOwners captured manifest graph targetName = do
  sourceEnvironment <- getSession
  sourceObservation <- liftIO (observeSourceGraph DiskInputs sourceEnvironment graph)
  timing <- liftIO readTimingEnabled
  observations <- liftIO (newIORef Map.empty)
  let boundedDetail detail = case splitAt 192 detail of
        (prefix, []) -> prefix
        (prefix, _) -> take 176 prefix ++ "...[truncated]"
      recordIO owner reason detail = when timing $
        modifyIORef' observations (Map.insert owner (reason, fmap boundedDetail detail))
      record owner reason detail = liftIO (recordIO owner reason detail)
      recordCandidate candidate = record (candidateUnit candidate, candidateModule candidate)
  decoded <- liftIO $ case captured of
    Nothing -> readModuleCandidatesWithGraphs (maybe [] scopeExecutionGraphs exactScope) manifest
    Just (Left failure) -> pure (Left failure)
    Just (Right capturedManifest) -> readCapturedModuleCandidatesWithGraphs
      (maybe [] scopeExecutionGraphs exactScope) capturedManifest
  result <- case decoded of
    Left reason -> do
      record ("", "<manifest>") CandidateManifestDecode (Just reason)
      pure Map.empty
    Right candidates -> do
      env <- getSession
      current <- liftIO (dependencyEvidenceFor DiskInputs env ([], True) graph [])
      let summaries = Map.fromList
            [ (ms_mod_name summary, summary)
            | ModuleNode _ summary <- mgModSummaries' graph
            , ms_hsc_src summary == HsSrcFile ]
          currentModules = Map.fromList
            [ (dependencyModuleName node, node)
            | node <- dependencyModules current
            , not (dependencyModuleBoot node) ]
          bootSummaries = Map.fromList
            [ (ms_mod_name summary,summary)
            | ModuleNode _ summary <- mgModSummaries' graph
            , ms_hsc_src summary == HsBootFile ]
          bootModules = Map.fromList
            [ (mkModuleName (dependencyModuleName node),node)
            | node <- dependencyModules current, dependencyModuleBoot node ]
          originalOwners = maybe Set.empty (Set.fromList . map fst . scopeLexical) exactScope
          protectedRoots = sourceFreeOwners
          offered = [candidate | candidate <- candidates
            , mkModuleName (candidateModule candidate) `Set.notMember` protectedRoots
            , mkModuleName (candidateModule candidate) /= targetName]
          parcels = [parcel | candidate <- offered, Just parcel <- [candidateExecutionSources candidate]]
          graphInventory = Map.fromList [(executionGraphSha256 graph',graph')
            | graph' <- maybe [] scopeExecutionGraphs exactScope ++ concatMap fst parcels]
          combinedGraphs = Map.elems graphInventory
          combinedReferences = maybe [] scopeExecutionOwners exactScope ++ map snd parcels
          combinedNative = maybe [] scopeExecutionNativeOwners exactScope ++ map candidateOriginalIdentity offered
          candidateProofs = Map.fromList [(candidateOriginalIdentity candidate,proveCandidate candidate)
            | candidate <- offered]
          candidateProof candidate = Map.findWithDefault (Right [])
            (candidateOriginalIdentity candidate) candidateProofs
          proveCandidate candidate = case candidateExecutionSources candidate of
            Nothing -> Right []
            Just (_,reference) -> do
              nodes <- executionSourceClosure combinedGraphs combinedReferences combinedNative
                [executionIdentityKey (executionRefIdentity reference)]
              let roots = [node | node <- nodes
                    , executionNodeIdentity node == candidateOriginalIdentity candidate]
              case roots of
                [root] | dependencyModuleSource (executionNodeModule root) == candidateSource candidate
                    && executionNodeSourceSha256 root == candidateSourceSha256 candidate -> Right nodes
                _ -> Left (ExecutionSourceChanged (candidateUnit candidate,candidateModule candidate))
          provenOriginals candidate = case candidateProof candidate of
            Left _ -> Map.empty
            Right nodes ->
              let direct = Set.fromList (concat
                    [executionNodeRequirements node | node <- nodes
                    , executionNodeIdentity node == candidateOriginalIdentity candidate])
              in Map.fromList [(key,node) | node <- nodes
                , let key = executionIdentityKey (executionNodeIdentity node)
                , key `Set.member` direct, key `Set.member` originalOwners]
          exactImportKey candidate qualifier name =
            let key = (candidateUnit candidate,name)
                local = case qualifier of
                  DependencyUnqualified -> True
                  DependencyThisUnit unit -> unit == candidateUnit candidate
                  DependencyOtherUnit _ -> False
            in if local && key `Set.member` originalOwners then Just key else Nothing
          -- A historical source path can become pathless only after the
          -- recipe resolves the complete dependency tuple to this original.
          normalizeImport candidate qualifier name boot selected =
            case exactImportKey candidate qualifier name of
              Nothing -> Just (qualifier,name,boot,selected)
              Just key -> do
                child <- Map.lookup key (provenOriginals candidate)
                unless (not boot && maybe True
                  (== dependencyModuleSource (executionNodeModule child)) selected) Nothing
                pure (qualifier,name,False,Nothing)
          candidateImportsMatch candidate node =
            let historical = mapM (\imported -> normalizeImport candidate
                  (candidateDependencyQualifier (candidateImportQualifier imported))
                  (candidateImportModule imported) (candidateImportBoot imported)
                  (candidateImportSelected imported)) (candidateImports candidate)
                currentImports = mapM (\imported -> normalizeImport candidate
                  (dependencyImportQualifier imported) (dependencyImportName imported)
                  (dependencyImportBoot imported) (dependencyImportSelected imported))
                  (dependencyModuleImports node)
                hidden imported = case candidateImportQualifier imported of
                  CandidateUnqualified -> local
                  CandidateThisUnit unit | unit == candidateUnit candidate -> local
                  _ -> False
                  where local = mkModuleName (candidateImportModule imported) `Set.member` sourceFreeOwners
                          && (candidateUnit candidate,candidateImportModule imported) `Set.notMember` originalOwners
            in not (any hidden (candidateImports candidate))
              && case (historical,currentImports) of
                (Just expected,Just actual) ->
                  let originalEdge (qualifier,name,_,_) = isJust (exactImportKey candidate qualifier name)
                      ordinary = sort . filter (not . originalEdge)
                      actualOriginals = Set.fromList [(candidateUnit candidate,name)
                        | edge@(_,name,_,_) <- actual, originalEdge edge]
                  -- Exact-produced evidence separates original imports from
                  -- ordinary source rows. Unchanged source bytes preserve the
                  -- authored qualifiers; the recipe binds their exact owners.
                  in ordinary expected == ordinary actual
                    && actualOriginals == Map.keysSet (provenOriginals candidate)
                _ -> False
          graphInventoryProof = do
            case exactScope of
              Nothing -> Right ()
              Just scope ->
                let mismatches = [(executionGraphSha256 graph',executionGraphProducer graph')
                      | graph' <- combinedGraphs
                      , executionGraphProducer graph' /= scopeProducerSha256 scope]
                in unless (null mismatches) (Left (CandidateExecutionProducerMismatch
                     (scopeProducerSha256 scope) mismatches))
            unless (executionSourceGraphsFit combinedGraphs) (Left CandidateExecutionGraphBudget)
            unless (length combinedReferences <= 4096)
              (Left (CandidateExecutionReferenceBudget (length combinedReferences)))
          candidateExecutionProof candidate = do
            graphInventoryProof
            either (Left . CandidateExecutionSourceFailure) Right (candidateProof candidate)
          candidateExecutionMatches candidate =
            either (const False) (const True) (candidateExecutionProof candidate)
          admissionDetail candidate CandidateExecutionProof =
            either (Just . show) (const Nothing) (candidateExecutionProof candidate)
          admissionDetail candidate CandidateImportTuple =
            case Map.lookup (candidateModule candidate) currentModules of
              Nothing -> Nothing
              Just node ->
                let historical = mapM (\imported -> normalizeImport candidate
                      (candidateDependencyQualifier (candidateImportQualifier imported))
                      (candidateImportModule imported) (candidateImportBoot imported)
                      (candidateImportSelected imported)) (candidateImports candidate)
                    currentImports = mapM (\imported -> normalizeImport candidate
                      (dependencyImportQualifier imported) (dependencyImportName imported)
                      (dependencyImportBoot imported) (dependencyImportSelected imported))
                      (dependencyModuleImports node)
                    limited label rows = label ++ "=" ++ show (take 2 rows)
                      ++ ";omitted=" ++ show (max 0 (length rows - 2))
                in Just $ case (historical, currentImports) of
                  (Just expected, Just actual) ->
                    let expectedCounts = Map.fromListWith (+) [(row, 1 :: Int) | row <- expected]
                        actualCounts = Map.fromListWith (+) [(row, 1 :: Int) | row <- actual]
                        changed = [(row, oldCount, newCount)
                          | row <- Set.toAscList (Map.keysSet expectedCounts `Set.union` Map.keysSet actualCounts)
                          , let oldCount = Map.findWithDefault 0 row expectedCounts
                          , let newCount = Map.findWithDefault 0 row actualCounts
                          , oldCount /= newCount]
                        actualOriginals = Set.toAscList (Set.fromList
                          [(candidateUnit candidate, name) | (qualifier, name, _, _) <- actual
                            , isJust (exactImportKey candidate qualifier name)])
                    in limited "normalized_changed_counts" changed
                      ++ ";" ++ limited "expected_originals" (Map.keys (provenOriginals candidate))
                      ++ ";" ++ limited "actual_originals" actualOriginals
                  _ -> "normalization_failed;" ++ limited "historical_raw" (candidateImports candidate)
                    ++ ";" ++ limited "current_raw"
                      [(dependencyImportQualifier imported, dependencyImportName imported,
                        dependencyImportBoot imported, dependencyImportSelected imported)
                        | imported <- dependencyModuleImports node]
          admissionDetail _ _ = Nothing
          candidateDependencyQualifier CandidateUnqualified = DependencyUnqualified
          candidateDependencyQualifier (CandidateThisUnit unit) = DependencyThisUnit unit
          candidateDependencyQualifier (CandidateOtherUnit unit) = DependencyOtherUnit unit
      let recordCandidateIO candidate = recordIO (candidateUnit candidate, candidateModule candidate)
      -- This scope contains reads and resolution only. No observation is carried
      -- into hydration, compiler work or the later publication proof.
      preflight <- liftIO $ withPackageRootObservations env $ \packageObservations ->
        fmap catMaybes $ forM candidates $ \candidate ->
          case (Map.lookup (mkModuleName (candidateModule candidate)) summaries,
                Map.lookup (candidateModule candidate) currentModules) of
            (Just summary, Just node) -> case
                [reason | (rejected, reason) <-
                  [ (ms_mod_name summary == targetName, CandidateTarget)
                  , (not (candidateExecutionMatches candidate), CandidateExecutionProof)
                  , (ms_mod_name summary `Set.member` protectedRoots, CandidateExactOwner)
                  , (candidateUnit candidate /= unitString (moduleUnit (ms_mod summary)), CandidateUnit)
                  , (not (candidateImportsMatch candidate node), CandidateImportTuple)
                  , (hasUntrackedCompileTimeExecution (ms_hspp_opts summary), CandidateUntrackedExecution)
                  , (backendGeneratesCode (backend (ms_hspp_opts summary))
                      && (Map.member (ms_mod_name summary) bootSummaries
                        || any candidateImportBoot (candidateImports candidate)), CandidateExecutionBoot)
                  , (gopt Opt_Pp (ms_hspp_opts summary), CandidatePreprocessor) ]
                , rejected] of
                reason : _ -> recordCandidateIO candidate reason (admissionDetail candidate reason) >> pure Nothing
                [] -> do
                  source <- traverse canonicalizePath
                    (ml_hs_file (ms_location summary))
                  if source /= Just (candidateSource candidate)
                    then recordCandidateIO candidate CandidateSourcePath
                      (Just ("historical=" ++ show (candidateSource candidate) ++ ";current=" ++ show source))
                      >> pure Nothing
                    else do
                      inspected <- (try (sourceEvidenceWithFingerprint
                        (candidateSource candidate))
                        :: IO (Either IOException (DependencySource, Fingerprint)))
                      packageCapture <- (try (candidateInputBody candidate
                        (candidatePackageImports candidate) (candidatePackageImportsSha256 candidate) (4 * 1024 * 1024))
                        :: IO (Either IOException ArtifactBytes))
                      let packageWitness = case packageCapture of
                            Left failure -> Left (show failure)
                            Right body | artifactSha256 body /= candidatePackageImportsSha256 candidate ->
                              Left "candidate package sidecar differs from its seal"
                            Right body -> decodeCapturedPackageImports
                              (ExactIfaceArtifact (candidateUnit candidate) (candidateModule candidate)
                                (candidateInterface candidate) (candidateInterfaceSha256 candidate) []) (artifactBytes body)
                      originalProduct <- (try (candidateInputBody candidate
                        (candidateProductPath candidate) (candidateProductSha256 candidate) (64 * 1024 * 1024))
                        :: IO (Either IOException ArtifactBytes))
                      packageSelected <- case packageWitness of
                        Left _ -> pure False
                        Right roots -> do
                          recorded <- and <$> mapM (fmap (either (const False) (const True))
                            . validatePackageImportRootWithin packageObservations) (packageInterfaces roots)
                          selectedImports <- forM (ms_textual_imps summary ++ ms_srcimps summary) $ \(qualifier, name) -> do
                            let exact = exactImportKey candidate (dependencyQualifier qualifier)
                                  (moduleNameString (unLoc name))
                            resolved <- case exact >>= (`Map.lookup` provenOriginals candidate) of
                              Just _ -> pure Nothing
                              Nothing -> Just <$> findImportedModule env (unLoc name) qualifier
                            case resolved of
                              Nothing -> pure (Right Nothing)
                              Just (Found _ owner)
                                | isHomeUnit (hsc_home_unit env) (moduleUnit owner)
                                  || owner == gHC_PRIM ->
                                    pure (Right Nothing)
                                | otherwise -> fmap Just <$> packageImportRootWithin packageObservations owner
                              _ -> pure (Left "direct import does not resolve")
                          pure $ recorded && case sequence selectedImports of
                            Left _ -> False
                            Right selected -> all (`elem` packageInterfaces roots) (catMaybes selected)
                      case (inspected, packageWitness, originalProduct) of
                        (Right (evidence, fingerprint), Right roots, Right productBytes)
                          | dependencySourceSha256 evidence /= candidateSourceSha256 candidate ->
                              recordCandidateIO candidate CandidateSourceSha Nothing >> pure Nothing
                          | fingerprint /= ms_hs_hash summary ->
                              recordCandidateIO candidate CandidateSummaryHash Nothing >> pure Nothing
                          | artifactSha256 productBytes /= candidateProductSha256 candidate ->
                              recordCandidateIO candidate CandidateNativeSha Nothing >> pure Nothing
                          | not packageSelected ->
                              recordCandidateIO candidate CandidatePackageSelection Nothing >> pure Nothing
                          | otherwise -> pure (Just (ms_mod_name summary, (candidate, summary, node, roots)))
                        (Left _, _, _) -> recordCandidateIO candidate CandidateSourceRead Nothing >> pure Nothing
                        (_, Left reason, _) -> recordCandidateIO candidate CandidatePackageRead (Just reason) >> pure Nothing
                        (_, _, Left _) -> recordCandidateIO candidate CandidateNativeRead Nothing >> pure Nothing
            (Nothing, _) -> recordCandidateIO candidate CandidateMissingSummary Nothing >> pure Nothing
            (_, Nothing) -> recordCandidateIO candidate CandidateMissingNode Nothing >> pure Nothing
      let initial = Map.fromList preflight
          requiredHome node =
            [ mkModuleName (dependencyImportName imported)
            | imported <- dependencyModuleImports node
            , isJust (dependencyImportSelected imported) ]
          requiredBoot node =
            [ mkModuleName (dependencyImportName imported)
            | imported <- dependencyModuleImports node
            , isJust (dependencyImportSelected imported), dependencyImportBoot imported ]
          bootClosed selected name = Map.member name bootSummaries
            && case Map.lookup name bootModules of
              Just node -> all (`Map.member` selected) (requiredHome node)
                && all (`Map.member` bootSummaries) (requiredBoot node)
              Nothing -> False
          dependencyClosed selected candidate node =
            all (\imported -> case exactImportKey candidate
                (dependencyImportQualifier imported) (dependencyImportName imported) of
              Just key -> Map.member key (provenOriginals candidate)
              Nothing -> isNothing (dependencyImportSelected imported)
                || Map.member (mkModuleName (dependencyImportName imported)) selected)
              (dependencyModuleImports node)
          shrink selected = Map.filterWithKey (\name (candidate, _, node, _) ->
            dependencyClosed selected candidate node
              && all (bootClosed selected) (requiredBoot node)
              && (not (Map.member name bootSummaries) || bootClosed selected name)) selected
          closed selected = let smaller = shrink selected in
            if Map.keysSet smaller == Map.keysSet selected then smaller else closed smaller
          admitted = closed initial
          artifact (candidate, _, _, _) = ExactIfaceArtifact
            (candidateUnit candidate) (candidateModule candidate)
            (candidateInterface candidate) (candidateInterfaceSha256 candidate)
            (candidateInterfaceRequirements candidate)
      forM_ (Map.elems (Map.difference initial admitted)) $ \(candidate, _, _, _) ->
        recordCandidate candidate CandidateClosedHome Nothing
      let recordAdmitted reason detail = forM_ (Map.elems admitted) $ \(candidate, _, _, _) ->
            recordCandidate candidate reason detail
      if Map.null admitted
        then pure Map.empty
        else do
          let candidates' = map artifact (Map.elems admitted)
              originals = maybe [] (map (\(iface,_,_) -> iface) . scopeInterfaces) exactScope
              values = maybe [] scopeValueInterfaces exactScope
          let canonicalRows = [(artifact tuple, candidatePackageImports candidate,
                candidatePackageImportsSha256 candidate)
                | tuple@(candidate,_,_,_) <- Map.elems admitted]
                ++ maybe [] scopeInterfaces exactScope
          proofsResult <- case expectedProducer of
            Nothing -> do
              recordAdmitted CandidateProducerUnavailable Nothing
              pure (Left (CandidateProducerUnavailable,"candidate admission requires the owning compiler producer"))
            Just producer -> liftIO $ fmap (fmap Map.fromList . sequence) $
              forM (Map.toAscList admitted) $ \(name,(candidate,_,_,_)) -> do
                checked <- validateCandidateCanonicalInterfaceProof producer canonicalRows candidate
                case checked of
                  Left reason -> pure (Left (CandidateCanonicalProof,reason))
                  Right proof -> fmap (either (\failure -> Left (CandidateNativeEvidence,show failure)) (\census -> Right (name,(proof,census))))
                    (validateCandidateNativeCensus proof candidate)
          case proofsResult of
            Left (reason,detail) -> recordAdmitted reason (Just detail) >> pure Map.empty
            Right descriptors -> do
              promoted <- liftIO (captureCanonicalProofs exactScope
                [(fst (descriptors Map.! name), if backendGeneratesCode (backend (ms_hspp_opts summary))
                    then ExecutableInterfaceUse else MetadataInterfaceUse)
                | (name,(_,summary,_,_)) <- Map.toAscList admitted])
              let proofs = Map.fromList (zip (Map.keys admitted) promoted)
              captured <- liftIO $ readVerifiedExactIfaceClosureWithCheckedValuesReader
                (\artifact -> case exactScope of
                  Just scope | artifact `elem` (originals ++ values) -> scopeInterfaceBytes scope artifact
                  _ -> case Map.lookup (mkModuleName (exactModule artifact)) proofs of
                    Just proof | artifact `elem` candidates' -> canonicalProofInterfaceBytes proof artifact
                    _ -> fail "candidate hydration leaves its captured interface closure") env
                (candidates' ++ originals) values
              let loaded = captured >>= \verified -> selectVerifiedExactInterfaces verified candidates'
                  originalInterfaces = captured >>= \verified -> selectVerifiedExactInterfaces verified originals
                  installLexical candidateGraph hydrated = case (exactScope,captured,originalInterfaces) of
                    (Nothing,_,_) -> pure (Right hydrated)
                    (Just scope,Right verified,Right originalIfaces) -> case
                        checkedValueImportAuthorityFromVerified verified values of
                      Left reason -> pure (Left reason)
                      Right checked -> do
                        let byOwner = Map.fromList [((exactUnit iface,exactModule iface),iface)
                              | (iface,_) <- originalIfaces]
                            lexical = [(iface,imports) | (key,imports) <- scopeLexical scope
                              , Just iface <- [Map.lookup key byOwner]]
                        do
                          selected <- either throwIO pure (selectCapturedInterfaceInputs verified (map fst originalIfaces))
                          owner <- hydrateInterfaceInputs hydrated selected
                          installLexicalInterfaces interfaceViews owner
                            (ExactLexicalInputs sourceObservation candidateGraph lexical checked noGeneratedScaffoldImports)
                            >>= pure . fmap installedLexicalEnvironment
                    _ -> pure (Left "candidate original interface closure unavailable")
              case loaded of
                Left reason -> recordAdmitted CandidateInterfaceRead (Just reason) >> pure Map.empty
                Right interfaces
                  | any (mi_used_th . snd) interfaces ->
                      recordAdmitted CandidateInterfaceTH Nothing >> pure Map.empty
                  | otherwise -> do
                      liftIO $ forM_ interfaces $ \(artifact',iface) ->
                        either throwIO pure (validateCandidateInterfaceRequirements
                          (proofs Map.! mkModuleName (exactModule artifact')) iface)
                      let selectedBoots = [summary | (name,summary) <- Map.toList bootSummaries,
                            Map.member name admitted]
                      let canonicalLoadGraph = mapMG (\summary -> summary
                            { ms_hspp_opts = canonicalizeRepresentationFlags (ms_hspp_opts summary) }) graph
                          nativeGraph = mapMG (\summary -> summary
                            { ms_hspp_opts = canonicalizeDFlags (ms_hspp_opts summary) }) (hsc_mod_graph env)
                          nativeSummary summary = summary
                            { ms_hspp_opts = canonicalizeDFlags (ms_hspp_opts summary) }
                      -- Current source selection checks the original native
                      -- interface profile. GHC executable demand subsequently
                      -- consumes the same finalized Core without a frontend.
                      hydratedResult <- hydrateCandidateHomeProductsWithOriginalsUsing forkContext env { hsc_mod_graph = nativeGraph }
                        canonicalLoadGraph interfaces (either (const []) id originalInterfaces)
                        installLexical
                        [nativeSummary summary | (_,summary,_,_) <- Map.elems admitted] selectedBoots
                      case hydratedResult of
                        Left reason -> recordAdmitted CandidateHydration (Just reason) >> pure Map.empty
                        Right hydrated -> do
                          setSession hydrated { hsc_mod_graph = hsc_mod_graph env }
                          liftIO $ forM_ (Map.elems admitted) $ \(_,summary,_,_) ->
                            validateCandidateCompilerViewProfile summary
                          recordAdmitted CandidateAccepted Nothing
                          pure (Map.mapWithKey (\name (candidate, summary, _, roots) -> AdmittedSourceCandidate
                            candidate roots (if backendGeneratesCode (backend (ms_hspp_opts summary))
                              then CandidateLoadForExecution else CandidateInterfaceOnly)
                            (proofs Map.! name) (snd (descriptors Map.! name)) summary) admitted)
  when timing $ liftIO $ do
    observed <- readIORef observations
    let counts = Map.fromListWith (+)
          [(reason, 1 :: Integer) | (reason, _) <- Map.elems observed]
    forM_ (Map.toAscList counts) $ \(reason, count) ->
      emitCount timing ("candidate_admission." ++ show reason) count
    forM_ (take 128 (Map.toAscList observed)) $ \((unit, name), (reason, detail)) ->
      compilerDiagnostic ("tidepool-candidate-admission owner=" ++ show (take 192 (unit ++ ":" ++ name))
        ++ " reason=" ++ show reason ++ " cycle=" ++ show requestIdentity
        ++ maybe "" ((" detail=" ++) . show) detail)
    emitCount timing "candidate_admission_rows_omitted" (toInteger (max 0 (Map.size observed - 128)))
  pure result

-- Every promoted candidate shares the batch's captured owner. Observe its
-- union once, then check fresh sources and the current selected package roots.
-- No current observation survives this terminal operation.
revalidateAdmittedCandidateInputs :: HscEnv -> [AdmittedSourceCandidate] -> IO ()
revalidateAdmittedCandidateInputs env candidates = do
  revalidateCanonicalProofInputs (map admittedCandidateProof candidates) >>= either fail pure
  forM_ candidates $ \admission -> do
    let candidate = admittedCandidateOriginal admission
    (source, _) <- sourceEvidenceWithFingerprint (candidateSource candidate)
    unless (dependencySourceSha256 source == candidateSourceSha256 candidate)
      (fail "accepted module candidate source changed before artifact publication")
  let roots = Set.toAscList (Set.fromList
        (concatMap (packageInterfaces . admittedCandidateRoots) candidates))
  forM_ roots $ \root -> validatePackageImportRoot env root >>= either fail pure

revalidateAcceptedCandidates :: HscEnv -> [AdmittedSourceCandidate] -> IO Bool
revalidateAcceptedCandidates env candidates = do
  validated <- try (revalidateAdmittedCandidateInputs env candidates) :: IO (Either IOException ())
  pure (either (const False) (const True) validated)

dependencyQualifier :: PkgQual -> DependencyQualifier
dependencyQualifier NoPkgQual = DependencyUnqualified
dependencyQualifier (ThisPkg unit) = DependencyThisUnit (unitString unit)
dependencyQualifier (OtherPkg unit) = DependencyOtherUnit (unitString unit)

-- | Capture import-resolution witnesses from the exact module graph. Package
-- imports have no selected home path; their ordered absent home candidates
-- remain evidence because creating one later would introduce shadowing.
-- Explicit exact imports have owner witnesses rather than source lookup
-- witnesses. The existing fresh-source evidence owner handles every remaining
-- import, including negative candidates for newly discovered dependencies.
sourceEvidenceGraph
  :: Maybe ExactScope -> ModuleGraph
  -> (ModuleGraph, [((String, String, Bool), [(DependencyQualifier, String, Bool, String)])])
sourceEvidenceGraph Nothing graph = (graph, [])
sourceEvidenceGraph (Just scope) graph = sourceEvidenceGraphFor exactOwners sourceOwners graph
  where
    exactOwners = Map.fromList [(mkModuleName (exactModule iface),exactUnit iface)
      | iface <- [value | (value,_,_) <- scopeInterfaces scope] ++ scopeValueInterfaces scope]
    checkedOwners = Set.fromList [(exactUnit iface,exactModule iface) | iface <- scopeValueInterfaces scope]
    sourceOwners = Map.fromList [(mkModuleName (exactModule iface),exactUnit iface)
      | (iface,_,_) <- scopeInterfaces scope
      , (exactUnit iface,exactModule iface) `Set.notMember` checkedOwners
      , Map.lookup (exactUnit iface,exactModule iface) (scopeInterfaceEvidence scope)
          /= Just CheckedValueEvidence]

-- Checked values are exact inputs too, so they leave no fresh source lookup
-- witness. Only SOURCE-role owners enter the completed source import receipt.
sourceEvidenceGraphFor :: Map.Map ModuleName String -> Map.Map ModuleName String -> ModuleGraph
  -> (ModuleGraph,[((String,String,Bool),[(DependencyQualifier,String,Bool,String)])])
sourceEvidenceGraphFor exactOwners sourceOwners graph =
  (if Map.null exactOwners then graph else mkModuleGraph (map strip nodes), map importsFor summaries)
  where
    nodes = mgModSummaries' graph
    summaries = [summary | ModuleNode _ summary <- nodes]
    selected owners qualifier imported = do
      unit <- Map.lookup (unLoc imported) owners
      case qualifier of
        NoPkgQual -> Just unit
        ThisPkg requested | unitString requested == unit -> Just unit
        _ -> Nothing
    importsFor summary =
      ((unitString (moduleUnit (ms_mod summary)), moduleNameString (ms_mod_name summary),
        ms_hsc_src summary == HsBootFile),
       if Map.null sourceOwners then [] else sort . nub $
         [(dependencyQualifier qualifier, moduleNameString (unLoc imported), boot, unit)
         | (boot, edges) <- [(False, ms_textual_imps summary), (True, ms_srcimps summary)]
         , (qualifier, imported) <- edges
         , Just unit <- [selected sourceOwners qualifier imported]])
    ordinary (qualifier, imported) = isNothing (selected exactOwners qualifier imported)
    strip (ModuleNode edges summary) = ModuleNode edges (summary
      { ms_textual_imps = filter ordinary (ms_textual_imps summary)
      , ms_srcimps = filter ordinary (ms_srcimps summary) })
    strip node = node

dependencyEvidenceFor
  :: SourceInputs -> HscEnv -> ([DependencySource], Bool) -> ModuleGraph -> [(ModuleName, ModuleFacts)]
  -> IO DependencyEvidence
dependencyEvidenceFor inputs env (sources, sourcesComplete) graph moduleFacts = do
  let held = case inputs of
        DiskInputs -> False
        HeldInputs {} -> True
      graphSummaries = [summary | ModuleNode _ summary <- mgModSummaries' graph]
  summarySources <- forM graphSummaries $ \summary ->
    case ml_hs_file (ms_location summary) of
      Nothing -> pure Nothing
      Just source -> Just <$> withSummarySource inputs source (evaluate . WS.sourceLabel) pure
  let selected = Map.fromList
        [ ((ms_mod_name summary, ms_hsc_src summary == HsBootFile), source)
        | (summary, Just source) <- zip graphSummaries summarySources
        ]
      homeSelection NoPkgQual name boot = Map.lookup (name, boot) selected
      homeSelection (ThisPkg unit) name boot
        | unit == homeUnitId (hsc_home_unit env) = Map.lookup (name, boot) selected
      homeSelection _ _ _ = Nothing
      allImports = sort . Set.toList . Set.fromList $
        [ (qualifier, unLoc imported, False)
        | summary <- graphSummaries
        , (qualifier, imported) <- ms_textual_imps summary
        ] ++
        [ (qualifier, unLoc imported, True)
        | summary <- graphSummaries
        , (qualifier, imported) <- ms_srcimps summary
        ]
      -- GHC's finder selects imports under this request's search order.
      -- Reused summaries retain preprocessing flags from their issuing
      -- request; concatenating those flags invents a different search order.
      roots = importPaths (hsc_dflags env)
      homeLookup (OtherPkg _) = False
      homeLookup _ = True
  -- Capture GHC's actual request-local search order. Absence and selected
  -- source checks still run freshly at their admission boundaries.
  searchPath <- captureDependencySearchPath
    (if any (\(qualifier, _, _) -> homeLookup qualifier) allImports then roots else [])
  absoluteCandidates <- forM allImports $ \(qualifier, imported, isBoot) -> do
    let chosen = homeSelection qualifier imported isBoot
        candidates = if not held && homeLookup qualifier
          then dependencyCandidates searchPath (moduleNameString imported) isBoot chosen
          else []
    pure DependencyResolution
      { dependencyResolutionQualifier = dependencyQualifier qualifier
      , dependencyResolutionModule = moduleNameString imported
      , dependencyResolutionBoot = isBoot
      , dependencyResolutionSelected = chosen
      , dependencyResolutionPaths = candidates
      }
  moduleNodes <- forM (zip graphSummaries summarySources) $ \(summary, sourcePath) -> do
    let name = ms_mod_name summary
        isBoot = ms_hsc_src summary == HsBootFile
        directImports = sort . Set.toList . Set.fromList $
          [ (qualifier, unLoc imported, False) | (qualifier, imported) <- ms_textual_imps summary ] ++
          [ (qualifier, unLoc imported, True) | (qualifier, imported) <- ms_srcimps summary ]
    pure DependencyModule
      { dependencyModuleUnit = unitString (moduleUnit (ms_mod summary))
      , dependencyModuleName = moduleNameString name
      , dependencyModuleBoot = isBoot
      , dependencyModuleSource = maybe "" id sourcePath
      , dependencyModuleImports =
          [ DependencyImport (dependencyQualifier qualifier) (moduleNameString imported) boot
              (homeSelection qualifier imported boot)
          | (qualifier, imported, boot) <- directImports
          ]
      , dependencyModuleProduct = if isBoot then ProductBoot else ProductInterfaceOnly
      }
  let complete = dependencyComplete held sourcesComplete graphSummaries moduleFacts absoluteCandidates
      packages = sort
        [ moduleNameString imported
        | (qualifier, imported, isBoot) <- allImports
        , not isBoot
        , isNothing (homeSelection qualifier imported False)
        ]
  pure DependencyEvidence
    { dependencyCacheSafe = complete
    , dependencySelectionComplete = complete
    , dependencySources = sources
    , dependencyResolutions = absoluteCandidates
    , dependencyPackages = packages
    , dependencyModules = moduleNodes
    }

-- Import and source rows can outlive a driver, but executable facts must
-- come from this cycle's actual module selection.
dependencyComplete :: Bool -> Bool -> [ModSummary] -> [(ModuleName, ModuleFacts)] -> [DependencyResolution] -> Bool
dependencyComplete held sourcesComplete graphSummaries moduleFacts absoluteCandidates =
  let factsByName = Map.fromList moduleFacts
      untrackedExecution summary =
        let flags = ms_hspp_opts summary
        in hasUnconditionallyUntrackedCompileTimeExecution flags
          || if ms_hsc_src summary == HsBootFile
              -- Boot summaries have no parsed observation in the executable
              -- walk. Never borrow the regular module's quote evidence.
              then xopt LangExt.QuasiQuotes flags
              else case Map.lookup (ms_mod_name summary) factsByName of
                Nothing -> True
                Just facts -> moduleFactHasDependentFiles facts
                  || moduleFactQuasiQuoteUse facts == HasQuasiQuotes
      hasUntrackedExecution = any untrackedExecution graphSummaries
      complete = sourcesComplete && not (any (moduleFactHasDependentFiles . snd) moduleFacts)
        && not hasUntrackedExecution
        && all (\resolution -> held || not (null (dependencyResolutionCandidates resolution))
              || case dependencyResolutionQualifier resolution of
                  DependencyOtherUnit _ -> True
                  _ -> False)
             absoluteCandidates
  in complete


-- ---------------------------------------------------------------------------
-- Resident compiler owner: immutable module versions outlive request capabilities.
-- ---------------------------------------------------------------------------

withResidentPipelineSelected :: [FilePath] -> (ResidentCompiler -> IO a) -> IO a
withResidentPipelineSelected baseIncludes useCompiler =
  withResidentPipelineSelectedRequests baseIncludes $ \runRequest ->
    runRequest (pure ()) useCompiler

withResidentPipelineSelectedRequests :: [FilePath] -> (RequestRunner -> IO a) -> IO a
withResidentPipelineSelectedRequests baseIncludes useRequests =
  withResidentCompilerScopes baseIncludes $ \runScope ->
    useRequests $ \clearRecovery action ->
      runScope clearRecovery (\scope -> action (scopedCompile scope))

-- Issued only after this scope has parsed the recipe and matched its slots.
-- The existing phase reference identifies the issuing scope; immutable facts
-- may be observed after close, but cannot authorize another scope or allowance.
data HeldWorldCellAdmission = HeldWorldCellAdmission (IORef CompilerPhase)
  HeldWorldQueryBinding WorldCellPrepareRequest HeldWorldCellPlan CompilerExecutionGrant CompilerExecutor
  (IORef WorldCellPrefix) WorldCellAdmissionInputs

-- Private compiler facts from successfully completed earlier stages. They grant
-- neither runtime values nor permission to publish a partial cell.
data PrefixHomeInterfaces = EmptyPrefixHomes
  | CompletedPrefixHomes HydratedExactInterfaces !(Map.Map (String,String) CanonicalInterfaceAdmission) !HomePackageTable

prefixHydratedInputs :: PrefixHomeInterfaces -> HydratedInterfaceClosure
prefixHydratedInputs EmptyPrefixHomes = emptyHydratedInterfaceClosure
prefixHydratedInputs (CompletedPrefixHomes selected _ _) = hydratedExactInputs selected

prefixHomeTable :: PrefixHomeInterfaces -> HomePackageTable
prefixHomeTable EmptyPrefixHomes = emptyHomePackageTable
prefixHomeTable (CompletedPrefixHomes _ _ table) = table

data WorldCellPrefix = WorldCellPrefix !Int PrefixHomeInterfaces ModuleGraph
  (Maybe WorldPrivateCompletion) [PlannedDeclarationInventory] (SegmentDemandScope WorldDemandBinding) [LocatedImport] WorldCellStageState

data WorldCellStageState = WorldStagePending | WorldStageRendered HeldWorldCellStage
  | WorldStageCompiled HeldWorldCellStage PendingWorldDependencies | WorldStageRetry CellSourcePlan

-- The admitted authored item and its reservation survive stage rendering and
-- generated-instance retries. Generated source has separate compilation
-- provenance; it cannot replace this original input fingerprint.
data HeldWorldCellItem = HeldWorldCellItem !Int PlannedCellSlot !BS.ByteString

heldWorldCellItemOrdinal :: HeldWorldCellItem -> Int
heldWorldCellItemOrdinal (HeldWorldCellItem ordinal _ _) = ordinal

heldWorldCellItemSlot :: HeldWorldCellItem -> PlannedCellSlot
heldWorldCellItemSlot (HeldWorldCellItem _ slot _) = slot

heldWorldCellItemSourceDigest :: HeldWorldCellItem -> BS.ByteString
heldWorldCellItemSourceDigest (HeldWorldCellItem _ _ digest) = digest

data HeldWorldCellStage = HeldWorldCellStage CellSourcePlan [HeldWorldCellItem] !Int WorldRenderedStage

data WorldRenderedStage
  = WorldRenderedTyped PreparedTypedSegmentSource CompilePurpose FilePath
  | WorldRenderedOriginal PlannedDeclaration CompilePurpose FilePath

heldWorldCellStagePlan :: HeldWorldCellStage -> CellSourcePlan
heldWorldCellStagePlan (HeldWorldCellStage plan _ _ _) = plan

heldWorldCellStageItems :: HeldWorldCellStage -> [HeldWorldCellItem]
heldWorldCellStageItems (HeldWorldCellStage _ items _ _) = items

heldWorldCellStageOffset :: HeldWorldCellStage -> Int
heldWorldCellStageOffset (HeldWorldCellStage _ _ offset _) = offset

heldWorldCellStagePath :: HeldWorldCellStage -> FilePath
heldWorldCellStagePath (HeldWorldCellStage _ _ _ (WorldRenderedTyped _ _ path)) = path
heldWorldCellStagePath (HeldWorldCellStage _ _ _ (WorldRenderedOriginal _ _ path)) = path

heldWorldCellStageTypedSource :: HeldWorldCellStage -> Maybe PreparedTypedSegmentSource
heldWorldCellStageTypedSource (HeldWorldCellStage _ _ _ (WorldRenderedTyped source _ _)) = Just source
heldWorldCellStageTypedSource _ = Nothing

heldWorldCellStageOriginal :: HeldWorldCellStage -> Maybe PlannedDeclaration
heldWorldCellStageOriginal (HeldWorldCellStage _ _ _ (WorldRenderedOriginal original _ _)) = Just original
heldWorldCellStageOriginal _ = Nothing

worldCellStagePurpose :: HeldWorldCellStage -> CompilePurpose
worldCellStagePurpose (HeldWorldCellStage _ _ _ (WorldRenderedTyped _ purpose _)) = purpose
worldCellStagePurpose (HeldWorldCellStage _ _ _ (WorldRenderedOriginal _ purpose _)) = purpose

heldWorldCellQuestion :: HeldWorldCellAdmission -> WorldCellPrepareRequest
heldWorldCellQuestion (HeldWorldCellAdmission _ _ question _ _ _ _ _) = question

heldWorldCellPlan :: HeldWorldCellAdmission -> CellSourcePlan
heldWorldCellPlan (HeldWorldCellAdmission _ _ _ (HeldWorldCellPlan plan) _ _ _ _) = plan

heldWorldCellSlots :: HeldWorldCellAdmission -> [(Word64,PlannedCellSlot)]
heldWorldCellSlots = worldCellPrepareSlots . heldWorldCellQuestion

-- | Transaction-issued operations share one thread/phase guard. A released
-- capability cannot access contexts retained by the worker for later requests.
data CompilerScope = CompilerScope
  { ownedScopedCompile :: ResidentCompiler
  , ownedScopedCompileCompleted :: CompletedResidentCompiler
  , ownedScopedReadExactScope :: FilePath -> IO (Either String ExactScope)
  , ownedScopedEnsureWorld :: ExactInputsRequest -> IO EnsureExactInputsOutcome
  , ownedScopedReadHeldWorld :: String -> String -> IO (Maybe HeldWorldQueryBinding)
  , ownedScopedQueryWorld :: Maybe HeldWorldQueryBinding -> CompilerExecutionGrant -> CompilerExecutor -> WorldQueryRequest -> IO BS.ByteString
  , ownedScopedPlanWorldCell :: CompilerExecutionGrant -> CompilerExecutor -> WorldCellPlanRequest -> IO BS.ByteString
  , ownedScopedValidateWorldCell :: CompilerExecutionGrant -> CompilerExecutor -> WorldCellPrepareRequest -> IO (Either WorldCellRefusal HeldWorldCellAdmission)
  , ownedScopedPrepareWorldCellStage :: HeldWorldCellAdmission -> IO (Maybe HeldWorldCellStage)
  , ownedScopedCompileWorldCell :: forall result. HeldWorldCellAdmission
      -> PipelineSelection result -> Set.Set SymbolIdentity
      -> IO (CompletedCompilerResult result)
  , ownedScopedCommitWorldDependencies :: HeldWorldCellAdmission -> PendingWorldDependencies -> IO ()
  , ownedScopedRunGhc :: forall result. Ghc result -> IO result
  , ownedScopedNativeProductProvenance :: IO NativeProductProvenance
  , ownedScopedParserFlags :: DynFlags
  , ownedScopedSessionMode :: !SessionMode
  }

-- Ordinary functions deliberately expose no record-update labels.
scopedCompile :: CompilerScope -> ResidentCompiler
scopedCompile = ownedScopedCompile

scopedNativeProductProvenance :: CompilerScope -> IO NativeProductProvenance
scopedNativeProductProvenance = ownedScopedNativeProductProvenance

scopedCompileCompleted :: CompilerScope -> CompletedResidentCompiler
scopedCompileCompleted = ownedScopedCompileCompleted

scopedReadExactScope :: CompilerScope -> FilePath -> IO (Either String ExactScope)
scopedReadExactScope = ownedScopedReadExactScope

-- Human evidence only; the existing typed acquisition result controls refusal.
-- Limit each untrusted field to 4 KiB UTF-8 BEFORE JSON escaping/allocation. Even
-- worst-case JSON escaping then stays below 74 KiB of the 16 MiB response allowance.
-- Diagnostic failure cannot replace the original rejection; cancellation still
-- follows the enclosing request's existing async/custody policy.
emitWorldAcquisitionRejection :: String -> FilePath -> String -> IO ()
emitWorldAcquisitionRejection reason manifest detail = do
  _ <- trySynchronous $ do
    let bounded = boundedDiagnosticText 4096
        message = "world input acquisition rejected: " ++ bounded reason
          ++ "\nmanifest: " ++ bounded manifest ++ "\ndetail: " ++ bounded detail
    compilerDiagnostic (renderDiag (Diag Nothing DiagError message))
  pure ()

-- Failure evidence uses the existing bounded diagnostic channel so temporary
-- World retirement cannot erase the actual rejected source. The 64 KiB source
-- allowance bounds reporting only; it does not restrict accepted source size.
-- Even worst-case JSON escaping stays below the 16 MiB response allowance.
emitWorldObservationSourceRejection :: DynFlags -> CapturedGeneratedScaffoldSource
  -> TypedSegmentFailure -> IO ()
emitWorldObservationSourceRejection flags captured reason = do
  _ <- trySynchronous $ do
    let path = capturedGeneratedScaffoldPath captured
        source = capturedGeneratedScaffoldBytes captured
        extensions = [show extension | extension <- [minBound .. maxBound], xopt extension flags]
        message = "world observation source rejected: " ++ boundedDiagnosticText 4096 (moduleDemandFailureDetail reason)
          ++ "\nsource path: " ++ boundedDiagnosticText 4096 path
          ++ "\nsource bytes: " ++ show (BS.length source)
          ++ "\nsource sha256: " ++ hexBytes (SHA256.hash source)
          ++ "\neffective extensions: " ++ boundedDiagnosticText 16384 (unwords extensions)
          ++ "\ncaptured source:\n" ++ boundedDiagnosticText 65536
            (Text.unpack (capturedGeneratedScaffoldText captured))
    compilerDiagnostic (renderDiag (Diag Nothing DiagError message))
  pure ()

moduleDemandFailureDetail :: TypedSegmentFailure -> String
moduleDemandFailureDetail failure = case failure of
  ModuleDemandParseRejected path detail -> "module parser rejected " ++ path ++ ":\n" ++ detail
  ModuleDemandQuasiQuoteRejected path names ->
    "module quasiquote policy rejected " ++ path ++ ": " ++ intercalate ", " names
  other -> show other

boundedDiagnosticText :: Int -> String -> String
boundedDiagnosticText limit value = case boundedUtf8 (toInteger limit) value of
  Just bytes -> Text.unpack (TextEncoding.decodeUtf8 bytes)
  Nothing -> prefix (limit - length truncated) value ++ truncated
  where
    truncated = "\n[diagnostic truncated]"
    prefix _ [] = []
    prefix remaining (character:rest)
      | width > remaining = []
      | otherwise = character : prefix (remaining-width) rest
      where
        point = ord character
        width | point <= 0x7f = 1
              | point <= 0x7ff = 2
              | point <= 0xffff = 3
              | otherwise = 4

scopedEnsureWorld :: CompilerScope -> ExactInputsRequest -> IO EnsureExactInputsOutcome
scopedEnsureWorld = ownedScopedEnsureWorld

scopedReadHeldWorld :: CompilerScope -> String -> String -> IO (Maybe HeldWorldQueryBinding)
scopedReadHeldWorld = ownedScopedReadHeldWorld

scopedQueryWorld :: CompilerScope -> Maybe HeldWorldQueryBinding -> CompilerExecutionGrant -> CompilerExecutor -> WorldQueryRequest -> IO BS.ByteString
scopedQueryWorld = ownedScopedQueryWorld

scopedPlanWorldCell :: CompilerScope -> CompilerExecutionGrant -> CompilerExecutor -> WorldCellPlanRequest -> IO BS.ByteString
scopedPlanWorldCell = ownedScopedPlanWorldCell

scopedValidateWorldCell :: CompilerScope -> CompilerExecutionGrant -> CompilerExecutor
  -> WorldCellPrepareRequest -> IO (Either WorldCellRefusal HeldWorldCellAdmission)
scopedValidateWorldCell = ownedScopedValidateWorldCell

scopedPrepareWorldCellStage :: CompilerScope -> HeldWorldCellAdmission -> IO (Maybe HeldWorldCellStage)
scopedPrepareWorldCellStage = ownedScopedPrepareWorldCellStage

-- This is an internal compiler operation on a fresh admitted prepare request,
-- never a generic Ghc callback or a second current-world/publication owner.
scopedCompileWorldCell :: CompilerScope -> HeldWorldCellAdmission
  -> PipelineSelection result -> Set.Set SymbolIdentity
  -> IO (CompletedCompilerResult result)
scopedCompileWorldCell scope = ownedScopedCompileWorldCell scope

scopedCommitWorldDependencies :: CompilerScope -> HeldWorldCellAdmission -> PendingWorldDependencies -> IO ()
scopedCommitWorldDependencies = ownedScopedCommitWorldDependencies

scopedRunGhc :: CompilerScope -> Ghc result -> IO result
scopedRunGhc scope = ownedScopedRunGhc scope

scopedParserFlags :: CompilerScope -> DynFlags
scopedParserFlags = ownedScopedParserFlags

scopedSessionMode :: CompilerScope -> SessionMode
scopedSessionMode = ownedScopedSessionMode

type ResidentCompiler = forall result.
  PipelineSelection result -> Set.Set SymbolIdentity -> CompilePurpose -> Maybe SessionScope
  -> FilePath -> [FilePath] -> Maybe FilePath -> IO result

-- Issued by the same guarded operation that completes the actual compiler result.
-- Recovery references belong to that selection, independent of later operations.
data WorldCellInputs = WorldCellInputs
  { worldCellSingleExecutableStage :: !Bool
  , worldCellResidentSource :: !(Maybe ArtifactBytes)
  , worldCellRetainedGenerations :: Map.Map SymbolIdentity Word64
  , worldCellCompilerInputReferences :: [WorldCellInputReference]
  , worldCellImportCompletion :: CompletedWorldImportAdmission
  , worldCellExactImports :: [((String,String,Bool),[(DependencyQualifier,String,Bool,String)])]
  , worldCellSourceBasis :: !WorldSourceBasis
  , worldCellHydratedInterfaces :: HydratedInterfaceClosure
  , worldCellSelectedInterfaces :: HydratedExactInterfaces
  , worldCellSelectedTypeInterfaces :: HydratedInterfaceClosure
  , worldCellDependencyBasis :: Maybe FrozenDependencyBasis
  }

worldCellSources :: WorldCellInputs -> WS.WorldSources
worldCellSources inputs = case worldCellSourceBasis inputs of
  WorldSourceBasis sources _ -> sources

worldCellSourceSelection :: WorldCellInputs -> Maybe SourceSelectedOriginals
worldCellSourceSelection inputs = case worldCellSourceBasis inputs of
  WorldSourceBasis _ selected -> selected

worldCellTypeInterfaces :: WorldCellInputs -> [(ExactIfaceArtifact,ArtifactBytes)]
worldCellTypeInterfaces = hydratedInterfaceProducts . worldCellSelectedTypeInterfaces

worldCellSourceImports :: WorldCellInputs -> IssuedSourceImports
worldCellSourceImports inputs = case worldCellImportCompletion inputs of
  CompletedWorldImportAdmission _ _ issued -> issued

worldCellSourceSnapshot :: WorldCellInputs -> (FilePath,BS.ByteString)
worldCellSourceSnapshot = sourceImportsSnapshot . worldCellSourceImports

worldCellSourceLength :: WorldCellInputs -> Int
worldCellSourceLength inputs = case worldCellSourceImports inputs of
  IssuedSourceImports _ bytes _ _ _ _ -> BS.length bytes

worldCellSourceImportRoles :: WorldCellInputs -> [(String,String,Bool,String,Int)]
worldCellSourceImportRoles = sourceImportsHomeRoles . worldCellSourceImports

-- | The facts issued by a World compilation, always together. The completion
-- route is a sum: an ordinary completion has no World data, while a World
-- completion carries both its input basis and the one pending dependency
-- completion issued by the same request. There is no empty World shape.
data WorldCompilerCompletion = WorldCompilerCompletion WorldCellInputs PendingWorldDependencies
  (Maybe (PlannedDeclaration,PlannedDeclarationInventory))

-- A private next stage may consume only the immediately preceding actual
-- completion borrowed by its admitted compiler cursor, not a same-World sibling.
requireWorldProductPredecessor :: PreparedPipelineResult -> WorldCompilerCompletion -> IO ()
requireWorldProductPredecessor prepared previous = requireWorldProductInputs prepared (Just previous)

requireWorldProductInputs :: PreparedPipelineResult -> Maybe WorldCompilerCompletion -> IO ()
requireWorldProductInputs prepared previous = case (ownedPprDependencies prepared,previous) of
  (WorldScoped _ _ _ Nothing _,Nothing) -> pure ()
  (WorldScoped _ _ _ (Just (WorldPrivateCompletion actual _ _ _ _ _)) _,Just (WorldCompilerCompletion _ expected _))
    | samePendingWorldDependencies actual expected -> pure ()
  _ -> throwIO WorldCellCorrupt

samePendingWorldDependencies :: PendingWorldDependencies -> PendingWorldDependencies -> Bool
samePendingWorldDependencies (PendingWorldDependencies executor world reference _ _ _ _ pending)
    (PendingWorldDependencies issued selected realization _ _ _ _ expected) =
  sameCompilerExecutor executor issued && world == selected && reference == realization && pending == expected

worldCompilerCompletionInputs :: WorldCompilerCompletion -> WorldCellInputs
worldCompilerCompletionInputs (WorldCompilerCompletion inputs _ _) = inputs

worldCompilerCompletionDependencies :: WorldCompilerCompletion -> PendingWorldDependencies
worldCompilerCompletionDependencies (WorldCompilerCompletion _ pending _) = pending

worldCompilerCompletionPlannedDeclaration :: WorldCompilerCompletion -> Maybe (PlannedDeclaration,PlannedDeclarationInventory)
worldCompilerCompletionPlannedDeclaration (WorldCompilerCompletion _ _ original) = original

-- A live compiled stage retains its actual result only until the paired writer
-- seals it. The completed predecessor below retains metadata, never this handle.
data CompiledWorldStage = CompiledWorldStage PreparedPipelineResult WorldCompilerCompletion WorldInputFacts
  !WorldNativeCoordinates RecoveryWorkspace (IO CompilerUniverse)
  (FinalizedSourceDependencies -> Map.Map Name FinalizedSourceDependencies -> Map.Map (String,String) CanonicalInterfaceProof -> IO ())

-- Identity facts describe the successfully compiled stage. They grant neither
-- an exact request nor permission to select native products.
data WorldCellStageIdentity
  = WorldExecutableStage !String
  | WorldDeclarationStage !Word64 !String !String
  | WorldPrologueStage !Word64 !String !String
  deriving (Eq, Show)

encodeWorldCellStageIdentity :: WorldCellStageIdentity -> WorldEncoding.Encoding
encodeWorldCellStageIdentity identity = case identity of
  WorldExecutableStage digest -> WorldEncoding.encodeListLen 2 <> text "exec" <> text digest
  WorldDeclarationStage ordinal unit owner -> original "declaration" ordinal unit owner
  WorldPrologueStage ordinal unit owner -> original "prologue" ordinal unit owner
  where
    text = WorldEncoding.encodeString . Text.pack
    original kind ordinal unit owner = WorldEncoding.encodeListLen 4 <> text kind
      <> WorldEncoding.encodeWord64 ordinal <> text unit <> text owner

worldProductContextDigest :: BS.ByteString -> BS.ByteString -> BS.ByteString
  -> WorldCellStageIdentity -> BS.ByteString -> BS.ByteString
worldProductContextDigest world plan admission identity producer = SHA256.hash (BS.concat
  [TextEncoding.encodeUtf8 (Text.pack "Tidepool world source compilation context v2\0")
  ,world,plan,admission,toStrictByteString (encodeWorldCellStageIdentity identity),producer])

data WorldProductIdentity = WorldProductIdentity !BS.ByteString !BS.ByteString !WorldCellStageIdentity

worldProductIdentityDigests :: WorldProductIdentity -> (BS.ByteString,BS.ByteString)
worldProductIdentityDigests (WorldProductIdentity producer context _) = (producer,context)

worldProductStageIdentity :: WorldProductIdentity -> WorldCellStageIdentity
worldProductStageIdentity (WorldProductIdentity _ _ identity) = identity

data WorldNativeCoordinates = WorldNativeCoordinates !BS.ByteString !BS.ByteString !BS.ByteString !Word64
  !WorldProductIdentity

compiledWorldOriginal :: CompiledWorldStage -> AdmittedFinalizedOriginal -> Maybe LiveOriginal
compiledWorldOriginal (CompiledWorldStage _ _ facts _ _ _ _) =
  admittedLiveOriginal (hexBytes (worldInputsProducer facts))

compiledWorldProductIdentity :: CompiledWorldStage -> IO WorldProductIdentity
compiledWorldProductIdentity (CompiledWorldStage _ _ _ (WorldNativeCoordinates _ _ _ _ identity) _ guard _) =
  guard >> pure identity

issueWorldProductIdentity :: WorldInputFacts -> WorldCellPrepareRequest -> HeldWorldCellStage
  -> WorldCompilerCompletion -> IO WorldProductIdentity
issueWorldProductIdentity facts question stage completion = do
  identity <- case (heldWorldCellStageTypedSource stage,worldCompilerCompletionPlannedDeclaration completion) of
    (Just source,Nothing) -> pure (WorldExecutableStage
      (typedSegmentPlanDigest (preparedTypedSegmentPlan source)))
    (Nothing,Just (_,inventory)) -> case heldWorldCellStageItems stage of
      [HeldWorldCellItem ordinal slot _] ->
        let (unit,owner) = plannedOriginalOwner inventory
        in case slot of
          PlannedDeclaration _ -> pure (WorldDeclarationStage (fromIntegral ordinal) unit owner)
          PlannedPrologue _ -> pure (WorldPrologueStage (fromIntegral ordinal) unit owner)
          _ -> throwIO WorldCellCorrupt
      _ -> throwIO WorldCellCorrupt
    _ -> throwIO WorldCellCorrupt
  let producer = worldInputsProducer facts
      context = worldProductContextDigest (worldInputsIdentityBytes facts)
        (SHA256.hash (worldCellPreparePlan question)) (worldCellPrepareAdmission question) identity producer
  pure (WorldProductIdentity producer context identity)

-- Recipes share the same frozen site and sibling evidence as the scaffold.
-- Only the issuing stage may acquire one, before dispatch to a lowering worker.
data DeferredSourceBody = DeferredSourceBody !MemoValidity !WholeSourceBody
  (PreparedBodyCache -> HomeSharing -> Maybe LiveOriginal -> IO HomeSupport)

data WholeSourceBody
  = ReusableSourceBody PreparedModule
  | PrepareSourceBody PreparedBodyReuse (IO PreparedModuleTask)

-- Reopening a source to extend its units refreshes only the owner's recovery
-- slice. Partial coverage never turns a validation-only memo into a product.
acquireCompiledWorldSourceUnits :: CompiledWorldStage -> PreparedBodyCache -> HomeSharing
  -> Module -> IO (Maybe HomeSupport)
acquireCompiledWorldSourceUnits stage cache sharing owner = withCompiledWorldStage stage $ \prepared completion ->
  forM (Map.lookup owner (ownedPprDeferredSources prepared)) $ \(DeferredSourceBody validity _ acquire) -> do
    receipt <- stageSourceVersion completion owner validity id
    acquire cache sharing receipt

acquireCompiledWorldSourceBody :: CompiledWorldStage -> Module
  -> IO (Maybe (PreparedBodyReuse, IO (PreparedModule, IO ())))
acquireCompiledWorldSourceBody stage owner = withCompiledWorldStage stage $ \prepared completion ->
  forM (Map.lookup owner (ownedPprDeferredSources prepared)) $ \(DeferredSourceBody validity whole _) -> case whole of
    ReusableSourceBody value -> pure (PreparedBodyReused,pure (value,remember completion validity value))
    PrepareSourceBody reuse acquire -> do
      task <- acquire
      pure (reuse,do
        value <- runPreparedModuleTask task
        pure (value,remember completion validity value))
  where
    remember completion validity value = withCompiledWorldStage stage $ \_ _ -> do
      unless (pmModule value == owner && pmHasOriginalRoster value && pmCoverage value == CompleteSourceModule)
        (throwIO WorldCellCorrupt)
      allocation <- evaluate value >>= makeStableName
      let promote node = case gmePayload (completedModuleEntry node) of
            ValidationOnly facts output acquisition ->
              let product' = ModuleProduct facts output value allocation acquisition
                  entry = (completedModuleEntry node) {gmePayload=ExecutableProduct product'}
              in node {completedModuleEntry=entry,completedModuleProducts=[product']}
            ExecutableProduct{} -> node
      void (stageSourceVersion completion owner validity promote)

stageSourceVersion :: WorldCompilerCompletion -> Module -> MemoValidity
  -> (CompletedModuleVersion -> CompletedModuleVersion) -> IO (Maybe LiveOriginal)
stageSourceVersion completion owner validity update = do
  let PendingWorldDependencies _ _ _ _ _ _ _ pending = worldCompilerCompletionDependencies completion
  staged <- pendingWorldVersions pending
  let selection = memoSelectionKey validity
      sources = stagedSourceVersions staged
      cached = Map.lookup owner (reusedSourceVersions staged)
      promoted = case cached of
        Just node | gmeValidity (completedModuleEntry node) == validity ->
          Map.insert owner (singleModuleVersion (update node)) sources
        _ -> Map.adjust (Map.adjust (Map.adjust update validity) selection) owner sources
  writeIORef pending (Just staged {stagedSourceVersions=promoted})
  pure $ do
    node <- cached
    guard (gmeValidity (completedModuleEntry node) == validity)
    completedModuleCapture node >>= sourceOriginal

withCompiledWorldStage :: CompiledWorldStage -> (PreparedPipelineResult -> WorldCompilerCompletion -> IO a) -> IO a
withCompiledWorldStage (CompiledWorldStage prepared completion _ _ _ guard _) use = guard >> use prepared completion

withCompiledWorldStageRecovery :: CompiledWorldStage
  -> (PreparedPipelineResult -> RecoveryWorkspace -> CompilerExecutor -> IO a) -> IO a
withCompiledWorldStageRecovery (CompiledWorldStage prepared completion _ _ recovery guard _) use = do
  void guard
  let PendingWorldDependencies executor _ _ _ _ _ _ _ = worldCompilerCompletionDependencies completion
  use prepared recovery executor

withCompiledWorldInputs :: CompiledWorldStage -> (WorldInputFacts -> IO a) -> IO a
withCompiledWorldInputs (CompiledWorldStage _ _ facts _ _ guard _) use = guard >> use facts

withCompiledWorldNativeCoordinates :: CompiledWorldStage
  -> (BS.ByteString -> BS.ByteString -> BS.ByteString -> Word64 -> IO a) -> IO a
withCompiledWorldNativeCoordinates (CompiledWorldStage _ _ _ (WorldNativeCoordinates admission world inputs stage _) _ guard _) use =
  guard >> use admission world inputs stage

inheritCompiledWorldCanonicalRecovery :: CompiledWorldStage -> OriginalReceiver -> OriginalVersion -> IO OriginalLowering
inheritCompiledWorldCanonicalRecovery (CompiledWorldStage _ completion _ _ recovery guard _) receiver version = do
  cache <- universeWorlds <$> guard
  let PendingWorldDependencies _ _ reference policy roots _ _ _ = worldCompilerCompletionDependencies completion
  inheritWorldCanonicalRecovery cache policy reference roots receiver recovery version

requireSameCompiledWorldStage :: CompiledWorldStage -> CompiledWorldStage -> IO ()
requireSameCompiledWorldStage first second = withCompiledWorldStage first $ \_ actual ->
  withCompiledWorldStage second $ \_ expected ->
    unless (samePendingWorldDependencies (worldCompilerCompletionDependencies actual)
      (worldCompilerCompletionDependencies expected)) (throwIO WorldCellCorrupt)

compiledWorldStageCompletion :: CompiledWorldStage -> WorldCompilerCompletion
compiledWorldStageCompletion (CompiledWorldStage _ completion _ _ _ _ _) = completion

finishCompiledWorldStage :: CompiledWorldStage -> [OriginalVersion] -> FinalizedSourceDependencies
  -> Map.Map Name FinalizedSourceDependencies -> Map.Map (String,String) CanonicalInterfaceProof
  -> FinalizedModuleArtifacts -> IO WorldCompilerCompletion
finishCompiledWorldStage (CompiledWorldStage prepared completion _ _ recovery guard finish) versions sources outputs certified artifacts = do
  void guard
  let target = tcg_mod (prTargetTcGblEnv (pprPipelineResult prepared))
  evictCompilerRecovery recovery (== target)
  sealWorldCanonicalRecovery (worldCompilerCompletionDependencies completion) versions certified artifacts
  finish sources outputs certified
  pure completion

-- A compiler result carries a private publication capability. Materialized-output
-- owners claim it before their terminal effects; only successful terminals publish.
data RecoveryPublicationState = RecoveryPending | RecoveryClaimed | RecoveryFinalizing | RecoveryConsumed deriving Eq
data PendingRecoveryPublication = PendingRecoveryPublication (IO ())
  (IORef RecoveryPublicationState) (IO (IO ()))
newtype ClaimedRecoveryPublication = ClaimedRecoveryPublication PendingRecoveryPublication
newtype TerminalRecoveryPublication = TerminalRecoveryPublication PendingRecoveryPublication

newPendingRecoveryPublication :: IO () -> IO (IO ()) -> IO PendingRecoveryPublication
newPendingRecoveryPublication guard prepare = PendingRecoveryPublication guard
  <$> newIORef RecoveryPending <*> pure prepare

claimRecoveryPublication :: PendingRecoveryPublication -> IO ClaimedRecoveryPublication
claimRecoveryPublication pending@(PendingRecoveryPublication guard state _) = mask $ \_ -> do
  guard
  previous <- atomicModifyIORef' state (\old ->
    (if old == RecoveryPending then RecoveryClaimed else old,old))
  unless (previous == RecoveryPending) (throwIO CheckedPurposeMismatch)
  pure (ClaimedRecoveryPublication pending)

claimRecoveryTerminal :: ClaimedRecoveryPublication -> IO TerminalRecoveryPublication
claimRecoveryTerminal (ClaimedRecoveryPublication pending@(PendingRecoveryPublication guard state _)) = mask_ $ do
  guard
  previous <- atomicModifyIORef' state (\old ->
    (if old == RecoveryClaimed then RecoveryFinalizing else old,old))
  unless (previous == RecoveryClaimed) (throwIO CheckedPurposeMismatch)
  pure (TerminalRecoveryPublication pending)

publishRecoveryPublication :: TerminalRecoveryPublication -> IO ()
publishRecoveryPublication (TerminalRecoveryPublication (PendingRecoveryPublication guard state prepare)) = mask $ \restore -> do
  guard
  previous <- atomicModifyIORef' state (\old -> (RecoveryConsumed,old))
  unless (previous == RecoveryFinalizing) (throwIO CheckedPurposeMismatch)
  commit <- restore prepare
  commit

completedCompilerPublication :: CompletedCompilerResult result -> Maybe PendingRecoveryPublication
completedCompilerPublication (CompletedOrdinaryCompilerResult _ _ _ pending) = Just pending
completedCompilerPublication CompletedWorldCompilerResult{} = Nothing

publishCompilerOnlyRecovery :: CompletedCompilerResult result -> IO ()
publishCompilerOnlyRecovery completed = forM_ (completedCompilerPublication completed)
  (\pending -> claimRecoveryPublication pending >>= claimRecoveryTerminal >>= publishRecoveryPublication)

-- A compiler-only prepared result is independently complete. Its optional later
-- output operation gets a distinct one-shot capability over the same workspace;
-- subsequent demand is not promoted by the earlier compiler completion.
publishCompilerOnlyPreparation :: CompletedCompilerResult result -> IO PendingRecoveryPublication
publishCompilerOnlyPreparation completed = case completedCompilerPublication completed of
  Nothing -> throwIO CheckedPurposeMismatch
  Just (PendingRecoveryPublication guard _ prepare) -> do
    publishCompilerOnlyRecovery completed
    newPendingRecoveryPublication guard prepare

data CompletedCompilerResult result
  = CompletedOrdinaryCompilerResult result RecoveryWorkspace (IO ()) PendingRecoveryPublication
  | CompletedWorldCompilerResult result RecoveryWorkspace (IO ()) WorldCompilerCompletion (Maybe CompiledWorldStage)

completedCompilerResult :: CompletedCompilerResult result -> result
completedCompilerResult (CompletedOrdinaryCompilerResult result _ _ _) = result
completedCompilerResult (CompletedWorldCompilerResult result _ _ _ _) = result

completedCompilerRecovery :: CompletedCompilerResult result -> RecoveryWorkspace
completedCompilerRecovery (CompletedOrdinaryCompilerResult _ recovery _ _) = recovery
completedCompilerRecovery (CompletedWorldCompilerResult _ recovery _ _ _) = recovery

completedCompilerWorldCompletion :: CompletedCompilerResult result -> Maybe WorldCompilerCompletion
completedCompilerWorldCompletion (CompletedOrdinaryCompilerResult _ _ _ _) = Nothing
completedCompilerWorldCompletion (CompletedWorldCompilerResult _ _ _ world _) = Just world

completedCompilerWorldStage :: CompletedCompilerResult result -> Maybe CompiledWorldStage
completedCompilerWorldStage (CompletedOrdinaryCompilerResult _ _ _ _) = Nothing
completedCompilerWorldStage (CompletedWorldCompilerResult _ _ _ _ stage) = stage

-- This closure retains only the issuing thread and its existing phase cell.
-- It does not keep the resident universe or a usable compiler capability alive.
completedCompilerGuard :: CompletedCompilerResult result -> IO ()
completedCompilerGuard (CompletedOrdinaryCompilerResult _ _ guard _) = guard
completedCompilerGuard (CompletedWorldCompilerResult _ _ guard _ _) = guard

type CompletedResidentCompiler = forall result.
  RequestDirectory -> PipelineSelection result -> Set.Set SymbolIdentity -> CompilePurpose -> Maybe SessionScope
  -> FilePath -> [FilePath] -> Maybe FilePath -> IO (CompletedCompilerResult result)

type RequestRunner = forall requestResult.
  IO () -> (ResidentCompiler -> IO requestResult) -> IO requestResult

type CompilerScopeRunner = forall requestResult.
  IO () -> (CompilerScope -> IO requestResult) -> IO requestResult

-- Metadata-only observation uses precisely the package setup of the resident
-- compiler. It has no source target and cannot run compile-time user code.
captureSupportedPackageProfile :: IO BS.ByteString
captureSupportedPackageProfile = do
  requireObservationPackageEnvironment
  libdir <- lookupEnv "TIDEPOOL_GHC_LIBDIR" >>= maybe
    (fail "package profile capture requires TIDEPOOL_GHC_LIBDIR") pure
  runGhc (Just libdir) $ do
    flags <- getSessionDynFlags
    _ <- setSessionDynFlags (gopt_set (extractionDynFlags flags []) Opt_ExternalInterpreter)
    env <- getSession
    liftIO (captureSupportedPackageProfileWith libdir env)

-- An exclusive request stops subsequent readers at the entrance while
-- current transactions drain. No transaction waits for an upgrade.
data CompilerGate = CompilerGate (MVar ()) (MVar Int) (MVar ())
data SessionMode = SingleSession | ConcurrentSessions deriving (Eq)
data Access = Shared | Exclusive
data AccessRequirement = BorrowInputs | HoldAccess !Access
type TransactionLease = IORef (Maybe Access)

newCompilerGate :: IO CompilerGate
newCompilerGate = CompilerGate <$> newMVar () <*> newMVar 0 <*> newMVar ()

enterGate :: CompilerGate -> Access -> IO ()
enterGate (CompilerGate entrance readers available) access =
  withMVar entrance $ \_ -> case access of
    Exclusive -> takeMVar available
    Shared -> modifyMVar_ readers $ \count -> do
      when (count == 0) (takeMVar available)
      pure $! count + 1

leaveGate :: CompilerGate -> Access -> IO ()
-- Returning a lease must survive cancellation racing END. While any reader
-- holds a lease, competing readers only update the count and cannot wait on
-- available. The last holder always returns an empty token. No user work,
-- I/O or potentially unbounded admission wait occurs in this section.
leaveGate (CompilerGate _ readers available) access = uninterruptibleMask_ $ case access of
  Exclusive -> putMVar available ()
  Shared -> modifyMVar_ readers $ \count -> do
    when (count == 1) (putMVar available ())
    pure $! count - 1

releaseTransaction :: CompilerGate -> TransactionLease -> IO ()
releaseTransaction gate lease = readIORef lease >>= mapM_ (leaveGate gate)


-- Input acquisition can precede either kind of task. It only borrows
-- shared access for its own duration. Once a task enters GHC its access
-- stays fixed through recovery, publication and scope cleanup.
withCompilerAccess :: CompilerGate -> TransactionLease -> AccessRequirement -> IO a -> IO a
withCompilerAccess gate lease selected action = do
  held <- readIORef lease
  case (held,selected) of
    (Just Shared,HoldAccess Exclusive) -> throwIO CheckedPurposeMismatch
    (Nothing,BorrowInputs) -> bracket_ (enterGate gate Shared) (leaveGate gate Shared) action
    (Nothing,HoldAccess access) -> do
      mask_ $ enterGate gate access >> writeIORef lease (Just access)
      action
    (Just _,_) -> action

cellAccess :: WorldCellPrepareRequest -> Access
cellAccess question
  | all (ordinary . snd) (worldCellPrepareSlots question) = Shared
  | otherwise = Exclusive
  where
    ordinary PlannedExpression = True
    ordinary (PlannedBind _) = True
    ordinary _ = False

withResidentCompilerScopes :: [FilePath] -> (CompilerScopeRunner -> IO a) -> IO a
withResidentCompilerScopes = withCompilerUniverse SingleSession

-- The worker holds shared admission for expression transactions and exclusive
-- admission for interpreter operations until the compiler scope has settled.
-- Each transaction gets its own GHC session cell, including during recovery.
withConcurrentCompilerScopes :: [FilePath] -> (CompilerScopeRunner -> IO a) -> IO a
withConcurrentCompilerScopes = withCompilerUniverse ConcurrentSessions

withCompilerUniverse :: SessionMode -> [FilePath] -> (CompilerScopeRunner -> IO a) -> IO a
withCompilerUniverse mode baseIncludes useRequests = do
  packageBoot <- readCompilerPackageBoot
  producer <- captureCompilerProducerIdentity
  timing <- readTimingEnabled
  (libdir,startupMs) <- timeSection (compilerPackageBootLibdir packageBoot)
  emitPhase timing "startup" startupMs
  -- Internal interpreters cannot retire a dynamic object epoch. The selected
  -- pinned GHC closure owns this executable alongside its libraries.
  let iserv = libdir </> ".." </> "bin" </> "ghc-iserv"
  available <- doesFileExist iserv
  unless available (fail "resident compiler GHC closure lacks ghc-iserv")
  runGhc (Just libdir) $ do
    parserFlags <- getSessionDynFlags
    liftIO (validateCompilerPackageBootConfiguration packageBoot parserFlags)
    let bootstrapFlags = gopt_set (extractionDynFlags parserFlags baseIncludes) Opt_ExternalInterpreter
    _ <- setSessionDynFlags bootstrapFlags
    initialized <- getSession
    -- GHC initializes the target's platform constants with its package universe.
    -- Retained views must reset to that initialized profile, not the bootstrap.
    let baseFlags = hsc_dflags initialized
    packageAssociation <- liftIO (validateCompilerPackageBoot packageBoot libdir initialized)
    worldDirectory <- liftIO $ case packageAssociation of
      Nothing -> pure Nothing
      Just _ -> do
        directory <- lookupEnv "TIDEPOOL_COMPILER_WORLD_DIRECTORY" >>= maybe
          (fail "rooted compiler requires its owned world directory") pure
        unless (isAbsolute directory) (fail "compiler world directory must be absolute")
        canonical <- canonicalizePath directory
        exists <- doesDirectoryExist directory
        unless (exists && canonical == directory) (fail "compiler world directory is not its canonical owned directory")
        pure (Just directory)
    interpreter <- liftIO (newIORef (CompilerInterpreterState 0 Map.empty))
    packageFinder <- liftIO (newPackageFinderFacts initialized)
    closed <- liftIO (retainClosedHomeContext packageFinder Nothing initialized)
    unless (null (eltsHpt (hsc_HPT closed)))
      (liftIO (throwIO CompilerBootContainsHomeInterfaces))
    -- Lazy package declarations can load more packages after the importing
    -- request ends. Keep that entire closure on the initialized package view,
    -- including transitive loads. Never retain a request hook or interpreter.
    let attach env = env { hsc_package_base = Just packages }
        packages = attach (closed { hsc_interp = Nothing })
        baseEnv = attach initialized
        boot = CompilerBootContext (attach closed) packageFinder
    setSession baseEnv
    packagePreparation <- liftIO $ case boot of
      CompilerBootContext environment _ -> newPackagePreparationContext environment
    originalInputs <- liftIO newExactInputOwner
    initialRecovery <- liftIO (newPackageRecoveryOwner originalInputs packagePreparation)
    worlds <- liftIO newCompilerWorldCache
    ordinary <- liftIO (newIORef (OrdinaryVersions Map.empty Map.empty))
    universe <- liftIO (newIORef (CompilerUniverse boot ordinary initialRecovery interpreter originalInputs packageAssociation worlds worldDirectory))
    -- The index owns backing retirement and publication. Borrowers can
    -- outlive eviction from the reuse index, including multiple borrowers
    -- of the same realization. No compilation runs under this lock.
    index <- liftIO (newMVar ())
    borrowers <- liftIO (newIORef Map.empty)
    handoffs <- liftIO (newIORef Seq.empty)
    handoffLimit <- liftIO getNumCapabilities
    gate <- liftIO newCompilerGate
    resident <- liftIO (newIORef ResidentAvailable)
    owner <- liftIO myThreadId
    -- This is the same freshly initialized NameCache/package owner that backs
    -- the universe. Readiness cannot precede actual package comparison.
    liftIO (emitCompilerPackageBootAcknowledgement packageAssociation)
    reifyGhc $ \originalSession ->
      let serialized :: forall r. IO r -> IO r
          serialized operation = withMVar index (const operation)
          borrowedExcept excluded (HeldCompilerWorld _ issued _ _) = do
            others <- readIORef borrowers
            references <- mapM readIORef (Map.elems (maybe others (\caller -> Map.delete caller others) excluded))
            pure (any (\case
              Just (HeldCompilerWorld _ other _ _) -> issued == other
              Nothing -> False) references)
          requireAvailable = readIORef resident >>= \case
            ResidentAvailable -> pure ()
            ResidentClosed -> throwIO CompilerTransactionReleased
            _ -> throwIO CompilerTransactionPoisoned
          dispatch :: CompilerScopeRunner
          dispatch clearRecovery action
            | mode == ConcurrentSessions = do
                requireAvailable
                session <- Session <$> newIORef baseEnv
                local <- newIORef ResidentAvailable
                caller <- myThreadId
                bracket (newIORef Nothing) (releaseTransaction gate) $ \lease ->
                  -- A prior transaction may have poisoned the process while
                  -- this scope waited for the gate.
                  runRequest session local caller
                    (\access operation -> withCompilerAccess gate lease access (requireAvailable >> operation))
                    clearRecovery action
            | otherwise = runRequest originalSession resident owner (const id) clearRecovery action
          runRequest :: Session -> IORef ResidentAvailability -> ThreadId -> (forall r. AccessRequirement -> IO r -> IO r) -> CompilerScopeRunner
          runRequest session availability ownerThread withAccess clearRecovery action =
            withCompletionRelease CompilerScopeRestore (acquire ownerThread availability)
              (release session availability ownerThread) (\heldWorld -> do
            let restoreBase = reflectGhc (setSession baseEnv) session
            active <- newIORef Nothing
            phase <- newIORef CompilerReady
            interrupted <- newIORef False
            interpreterAttempt <- newIORef InterpreterConfirmed
            pendingRecovery <- newIORef Nothing
            operationPurpose <- newIORef "request"
            operationIdentity <- newTimingRequestIdentity >>= newIORef
            let requireReady = do
                  caller <- myThreadId
                  unless (caller == ownerThread) (throwIO CompilerTransactionWrongThread)
                  state <- readIORef phase
                  case state of
                    CompilerReady -> pure ()
                    CompilerRunning -> throwIO CompilerTransactionBusy
                    CompilerFailed -> throwIO CompilerTransactionFailed
                    CompilerClosed -> throwIO CompilerTransactionReleased
                -- Recovery owns both the fixed release actions and permission
                -- to resume this scope. Callers receive the original failure,
                -- never an unconditional resume operation or recovery flag.
                recoverFailedScope :: forall result. SomeException -> IO result
                recoverFailedScope failure = mask $ \_ -> do
                  writeIORef phase CompilerFailed
                  writeIORef availability ResidentPoisoned
                  case fromException failure :: Maybe SomeAsyncException of
                    Just _ -> writeIORef interrupted True >> throwIO failure
                    Nothing -> do
                      case fromException failure of
                        Just CompilerTransactionPoisoned -> do
                          -- This operation already observed an unsettled
                          -- interpreter. Preserve it without retrying retirement.
                          assessment <- captureCompletion (throwIO failure :: IO ())
                          writeIORef pendingRecovery (Just assessment)
                          throwIO failure
                        _ -> pure ()
                      recovery <- captureCompletion $ do
                        -- Failed home/finder/memo choices remain private. Fixed
                        -- package facts retain their existing lazy owners.
                        mutation <- readIORef interpreterAttempt
                        failures <- attemptReleases $
                          [(CompilerScopeRestore, clearRecovery)
                          ,(CompilerScopeRestore, writeIORef active Nothing)
                          ,(CompilerScopeRestore, recoverCompilerInterpreter interpreter baseEnv
                            (mutation == InterpreterMutationPending))] ++
                          (if mutation == InterpreterMutationPending then
                            [(CompilerScopeRestore, do
                                purpose <- readIORef operationPurpose
                                identity <- readIORef operationIdentity
                                emitReuse timing (ReuseContext identity purpose)
                                  NativeImage ReuseEpochRotated Recovery Nothing 1 Nothing)]
                          else []) ++ [(CompilerScopeRestore, restoreBase)]
                        completed <- captureCompletion (pure ())
                        finishCompletion (appendCleanupFailures completed failures)
                      case completionResult recovery of
                        BodySucceeded () -> do
                          writeIORef phase CompilerReady
                          writeIORef availability ResidentBusy
                        _ -> writeIORef pendingRecovery (Just recovery)
                      -- The scope owns recovery cleanup reporting at settlement.
                      -- This call reports only its original operation failure.
                      throwIO failure
                runGuarded :: forall result. AccessRequirement -> IO result -> IO result
                runGuarded access operation = mask $ \restore -> do
                  caller <- myThreadId
                  unless (caller == ownerThread) (throwIO CompilerTransactionWrongThread)
                  previous <- atomicModifyIORef' phase $ \state ->
                    (if state == CompilerReady then CompilerRunning else state,state)
                  case previous of
                    CompilerReady -> pure ()
                    CompilerRunning -> throwIO CompilerTransactionBusy
                    CompilerFailed -> throwIO CompilerTransactionFailed
                    CompilerClosed -> throwIO CompilerTransactionReleased
                  writeIORef interpreterAttempt InterpreterConfirmed
                  result <- restore (withAccess access operation) `catch` recoverFailedScope
                  writeIORef interpreterAttempt InterpreterConfirmed
                  writeIORef phase CompilerReady
                  pure result
                compile :: ResidentCompiler
                compile selection retained purpose mscope path includes products =
                  do
                    completed <- compileCompleted ProcessDirectory selection retained purpose mscope path includes products
                    publishCompilerOnlyRecovery completed
                    pure (completedCompilerResult completed)
                compileCompleted :: CompletedResidentCompiler
                compileCompleted directory selection retained purpose mscope path includes products = runGuarded (HoldAccess Exclusive) $ do
                  requestIdentity <- newTimingRequestIdentity
                  writeIORef operationIdentity requestIdentity
                  writeIORef operationPurpose (compilePurposeLabel purpose)
                  selected <- readIORef universe
                  reflectGhc
                    (residentCompileOne requireReady producer selection retained selected active interpreterAttempt baseEnv baseFlags
                      timing requestIdentity purpose mscope path directory includes products) session
                readScope manifest = runGuarded (HoldAccess Exclusive) $ do
                  selected <- readIORef universe
                  readExactScopeWithOwner (universeOriginalInputs selected) manifest
                readHeldWorld root reference = runGuarded BorrowInputs $ do
                  held <- readIORef heldWorld
                  case held of
                    Just (HeldCompilerWorld facts issued _ _)
                      | root == worldInputsIdentity facts && reference == worldRealizationText issued -> do
                          let identity = worldInputsIdentity facts
                          _ <- evaluate (length identity + length (worldRealizationText issued))
                          pure (Just (HeldWorldQueryBinding identity issued))
                    _ -> pure Nothing
                ensureWorld request
                  | not (validExactInputsRequest request) = runGuarded BorrowInputs (pure (ExactInputsRejected InvalidRealization))
                  | otherwise = ensureAdmittedWorld request
                ensureAdmittedWorld (ExactInputsRequest root acquisition) = runGuarded BorrowInputs $ serialized $ do
                  selected <- readIORef universe
                  held <- readIORef heldWorld
                  let currentWorld = held <|> lookupCompilerWorld root (universeWorlds selected)
                      install event world@(HeldCompilerWorld facts reference _ _) = do
                        writeIORef heldWorld (Just world)
                        observeCompilerWorld timing selected event root (worldRealizationText reference) (Just world)
                        pure (ExactInputsReady (worldInputsIdentity facts) (worldRealizationText reference)
                          (worldAdmissionResidency (optionalInputByteLimit (exactInputRetentionLimits (universeOriginalInputs selected))) world))
                      publish world@(HeldCompilerWorld facts reference _ _) = do
                        selected <- readIORef universe
                        let (nextWorlds,evicted) = admitCompilerWorld
                              (optionalInputByteLimit (exactInputRetentionLimits (universeOriginalInputs selected))) root world (universeWorlds selected)
                            retiredWorlds = if null evicted then universeWorlds selected
                              else removeCompilerWorld root nextWorlds
                        _ <- evaluate (toInteger (length evicted) + fst (compilerWorldCacheCharge retiredWorlds))
                        retired <- evaluate (selected {universeWorlds=retiredWorlds})
                        held <- evaluate (Just world)
                        ready <- evaluate (ExactInputsReady (worldInputsIdentity facts) (worldRealizationText reference)
                          (worldAdmissionResidency (optionalInputByteLimit (exactInputRetentionLimits (universeOriginalInputs selected))) world))
                        -- Retire old private owners before unlinking their backing.
                        -- The shared reservation remains conservative until cleanup
                        -- succeeds; failure retains it and retires this worker.
                        writeIORef universe retired
                        failures <- attemptReleases
                          [(CompilerScopeRestore, do
                              observeCompilerWorld timing retired WorldEvicted
                                (worldInputsIdentity oldFacts) (worldRealizationText oldReference) (Just old)
                              inUse <- borrowedExcept Nothing old
                              unless inUse (retireCompilerWorldBacking timing universe old))
                          | old@(HeldCompilerWorld oldFacts oldReference _ _) <- evicted]
                        released <- captureCompletion (pure ())
                        finishCompletion (appendCleanupFailures released failures)
                        settled <- readIORef universe
                        let (settledWorlds,unexpected) = if null evicted then (nextWorlds,[])
                              else admitCompilerWorld
                                (optionalInputByteLimit (exactInputRetentionLimits (universeOriginalInputs settled))) root world (universeWorlds settled)
                            finalNext = settled {universeWorlds=settledWorlds}
                            settledBytes = fst (compilerWorldCacheCharge settledWorlds)
                        unless (null unexpected) (throwIO WorldQueryCorrupt)
                        _ <- evaluate finalNext
                        finalResult <- evaluate (ready,world,finalNext)
                        -- No fallible or interruptible work follows decoder commit.
                        commitWorldInputRetention (universeOriginalInputs selected) (compilerWorldPayloads settledWorlds) settledBytes $ do
                          writeIORef universe finalNext
                          writeIORef heldWorld held
                        pure finalResult
                      conflicting = case held of
                        -- A transaction holds one physical realization through
                        -- END, even if eviction admits this logical root again.
                        Just (HeldCompilerWorld facts issued _ _) -> worldInputsIdentity facts /= root ||
                          case acquisition of
                            ResidentExactInputs requested -> requested /= worldRealizationText issued
                            _ -> False
                        Nothing -> False
                  case universePackageAssociation selected of
                    Nothing -> pure (ExactInputsRejected UnsupportedOperation)
                    Just _ | conflicting -> pure (ExactInputsRejected InvalidRealization)
                    Just association -> case acquisition of
                      SuccessorExactInputs predecessor reference manifest -> do
                        let previous = case held <|> lookupCompilerWorld predecessor (universeWorlds selected) of
                              Just world@(HeldCompilerWorld facts issued _ _)
                                | worldInputsIdentity facts == predecessor && worldRealizationText issued == reference -> Just world
                              _ -> Nothing
                        case previous of
                          Nothing -> do
                            observeCompilerWorld timing selected WorldNeedsAcquisition root reference Nothing
                            pure (ExactInputsNeedsAcquisition root (if take 64 reference /= hexBytes (servicePackageWorkerInstance association) then WorldDifferentWorker else WorldNotResidentOnThisWorker))
                          Just base@(HeldCompilerWorld baseFacts _ _ _) -> do
                            acquired <- try (readWorldSuccessorWithOwner (universeOriginalInputs selected) baseFacts manifest)
                            case acquired of
                              Left (WorldInputsFailure cause detail) -> do
                                emitWorldAcquisitionRejection ("successor read/decode " ++ show cause) manifest detail
                                pure (ExactInputsRejected AcquisitionRejected)
                              Right successor
                                | worldInputsIdentity (worldSuccessorFacts successor) /= root -> do
                                    emitWorldAcquisitionRejection "successor world identity mismatch" manifest
                                      ("expected " ++ root ++ "; captured " ++ worldInputsIdentity (worldSuccessorFacts successor))
                                    pure (ExactInputsRejected InvalidRoot)
                                | otherwise -> case currentWorld of
                                    Just world -> install WorldCompleteReused world
                                    Nothing -> do
                                      issued <- newWorldRealization (servicePackageWorkerInstance association)
                                      let facts = worldSuccessorFacts successor
                                      (ready,world,committed) <- retainHeldWorldSuccessor universe base successor issued publish
                                      emitCount timing "world.successor.inherited_realizations" 1
                                      let event = case lookupCompilerWorld root (universeWorlds committed) of
                                            Just _ -> WorldAdmittedRetained
                                            Nothing -> WorldAdmittedActiveOnly
                                      observeCompilerWorld timing committed event root (worldRealizationText issued) (Just world)
                                      pure ready
                      ResidentExactInputs reference ->
                        case currentWorld of
                          Just world@(HeldCompilerWorld _ issued _ _) | worldRealizationText issued == reference ->
                            install (maybe WorldResidentRetainedHit (const WorldResidentHeldHit) held) world
                          _ -> do
                            observeCompilerWorld timing selected WorldNeedsAcquisition root reference Nothing
                            pure (ExactInputsNeedsAcquisition root (if take 64 reference /= hexBytes (servicePackageWorkerInstance association) then WorldDifferentWorker else WorldNotResidentOnThisWorker))
                      CompleteExactInputs manifest -> do
                        acquired <- try (readWorldInputsWithOwner (universeOriginalInputs selected) manifest)
                        case acquired of
                          Left (WorldInputsFailure cause detail) -> do
                            emitWorldAcquisitionRejection ("read/decode " ++ show cause) manifest detail
                            pure (ExactInputsRejected AcquisitionRejected)
                          Right facts
                            | worldInputsIdentity facts /= root -> do
                                emitWorldAcquisitionRejection "world identity mismatch" manifest
                                  ("expected " ++ root ++ "; captured " ++ worldInputsIdentity facts)
                                pure (ExactInputsRejected InvalidRoot)
                            | worldInputsProfile facts /= servicePackageProfile association
                              || Just (CompilerProducerIdentity (worldInputsProducer facts)) /= producer -> do
                                when (worldInputsProfile facts /= servicePackageProfile association) $
                                  emitWorldAcquisitionRejection "package profile mismatch" manifest
                                    ("expected " ++ hexBytes (servicePackageProfile association)
                                      ++ "; captured " ++ hexBytes (worldInputsProfile facts))
                                when (Just (CompilerProducerIdentity (worldInputsProducer facts)) /= producer) $
                                  emitWorldAcquisitionRejection "compiler producer mismatch" manifest
                                    ("expected " ++ maybe "<unset compiler producer>" (\(CompilerProducerIdentity value) -> hexBytes value) producer
                                      ++ "; captured " ++ hexBytes (worldInputsProducer facts))
                                pure (ExactInputsRejected AcquisitionRejected)
                            | otherwise -> case currentWorld of
                                Just world -> install WorldCompleteReused world
                                Nothing -> do
                                    reference <- newWorldRealization (servicePackageWorkerInstance association)
                                    directory <- maybe (throwIO WorldQueryUnavailable) pure (universeWorldDirectory selected)
                                    (ready,world,committed) <- materializeWorldSourcesWithRelease
                                      (void . releaseRegisteredWorldMaterialization universe) directory (worldInputsSources facts)
                                      (worldInputsSourceModuleHints facts) $ \materialized -> do
                                        table <- newIORef emptyWorldPreparedModules
                                        primary <- admitWorldPrimaryDecoder selected facts
                                        let world = HeldCompilerWorld facts reference (materialized {worldBackingPrimary=primary}) table
                                        _ <- evaluate (length (worldRealizationText reference))
                                        current <- readIORef universe
                                        writeIORef universe current
                                          {universeWorlds=registerWorldBacking world (universeWorlds current)}
                                        publish world
                                    -- The unpublished-directory owner has transferred custody.
                                    -- Observation cannot make that owner unlink this world.
                                    let event = case lookupCompilerWorld root (universeWorlds committed) of
                                          Just _ -> WorldAdmittedRetained
                                          Nothing -> WorldAdmittedActiveOnly
                                        HeldCompilerWorld _ reference _ _ = world
                                    observeCompilerWorld timing committed event root (worldRealizationText reference) (Just world)
                                    pure ready
                queryWorld expected grant executor question = runGuarded (HoldAccess Exclusive) $ do
                  requireCompilerExecutorOpen executor
                  held <- readIORef heldWorld
                  case (expected,held) of
                    (Just (HeldWorldQueryBinding identity reference),Just world@(HeldCompilerWorld current issued _ _))
                      | worldInputsIdentity current == identity && issued == reference
                        && worldQueryIdentity question == identity
                        && worldQueryRealization question == worldRealizationText reference -> do
                          selected <- readIORef universe
                          let requireQueryActive = do
                                caller <- myThreadId
                                unless (caller == ownerThread) (throwIO CompilerTransactionWrongThread)
                                currentPhase <- readIORef phase
                                unless (currentPhase == CompilerRunning) (throwIO CompilerTransactionReleased)
                                requireCompilerExecutorOpen executor
                                currentWorld <- readIORef heldWorld
                                case currentWorld of
                                  Just (HeldCompilerWorld facts heldReference _ _)
                                    | worldInputsIdentity facts == identity && heldReference == reference -> pure ()
                                  _ -> throwIO WorldCellUnavailable
                          bracket (reflectGhc getSession session) (\original -> reflectGhc (setSession original) session) $ \_ ->
                            reflectGhc (case worldQueryQuestion question of
                              WorldPublicModuleQuery operand -> runWorldPublicModule producer selected baseEnv timing world grant executor operand
                              WorldScopedQuery operand -> handleWorldObservationFailure operand (worldInputsIdentityBytes current)
                                (runWorldObservation requireQueryActive producer selected baseEnv timing interpreterAttempt world grant executor operand)) session
                    _ -> pure (encodeUnavailableWorldQuery question)
                planWorldCell _grant executor question = runGuarded BorrowInputs $ do
                  requireCompilerExecutorOpen executor
                  case (producer,packageAssociation) of
                    (Just (CompilerProducerIdentity issued),Just _) ->
                      timeDetailPhase timing "world_cell" "plan_issue" $ do
                        emitCount timing "world.cell.plan_parses" 1
                        let recipe = worldCellPlanRecipe question
                            basis = PlanBasis (worldCellPlanIdentity question) issued (worldCellPlanOperand question)
                              (worldCellPlanSyntax question) recipe
                        entry@(PlannedSyntax _ receipt _ _) <- issueCellSyntax baseFlags executor basis
                        -- The reservation round trip separates these requests.
                        -- Keep a bounded window of ordinary pending plans.
                        case recipe of
                          ResidentWorldCell{} -> atomicModifyIORef' handoffs $ \plans ->
                            (Seq.take handoffLimit (entry Seq.<| plans),())
                          WorldCellRecipe{} -> pure ()
                        pure receipt
                    _ -> throwIO WorldCellUnavailable
                validateWorldCell grant executor question = runGuarded (HoldAccess (cellAccess question)) $ do
                  requireCompilerExecutorOpen executor
                  held <- readIORef heldWorld
                  case held of
                    Just world@(HeldCompilerWorld facts issued _ _)
                      | worldCellPrepareIdentity question == worldInputsIdentity facts
                        && worldCellPrepareRealization question == worldRealizationText issued -> do
                          selected <- readIORef universe
                          let basis = PlanBasis (worldInputsIdentityBytes facts) (worldInputsProducer facts)
                                (operandSemanticIdentity <$> worldCellPrepareOperand question)
                                (heldWorldCellSyntax facts) (worldCellPrepareRecipe question)
                          admitted <- timeDetailPhase timing "world_cell" "plan_check" $ do
                            transferred <- takePlannedSyntax handoffs (worldCellPreparePlan question)
                            issuedPlan <- case transferred of
                              Just parsed@(PlannedSyntax previous _ _ _) | previous == basis ->
                                emitCount timing "world.cell.plan_handoffs" 1 >> pure parsed
                              _ -> do
                                emitCount timing "world.cell.admission_parses" 1
                                issueCellSyntax baseFlags executor basis
                            evaluate (validateHeldWorldCell question issuedPlan)
                          case admitted of
                            Left refusal -> pure (Left refusal)
                            Right (plan,inherited) -> do
                              reader <- newHeldWorldReader selected world
                              captured <- forM (worldCellPrepareOperand question) $ \(WorldCellOperandRequest descriptor sha semantic) ->
                                readWorldCellOperandWithOwner reader baseEnv facts descriptor sha semantic
                                  `catch` translateHeldWorldInputFailure descriptor
                              requireCompilerExecutorOpen executor
                              world <- readIORef heldWorld >>= maybe (throwIO WorldCellUnavailable) pure
                              selected <- readIORef universe
                              basis <- serialized (heldWorldDemandScope selected timing world)
                              prefix <- newIORef (WorldCellPrefix 0 EmptyPrefixHomes (mkModuleGraph []) Nothing [] basis inherited WorldStagePending)
                              pure (Right (HeldWorldCellAdmission phase
                                (HeldWorldQueryBinding (worldInputsIdentity facts) issued) question plan grant executor prefix (WorldCellAdmissionInputs reader captured)))
                    _ -> pure (Left WorldCellUnavailable)
                prepareWorldCellStage (HeldWorldCellAdmission issuingPhase expected question (HeldWorldCellPlan plan) _ executor prefixRef _) = runGuarded (HoldAccess Shared) $ do
                  unless (issuingPhase == phase) (throwIO CheckedPurposeMismatch)
                  requireCompilerExecutorOpen executor
                  held <- readIORef heldWorld
                  case (expected,held) of
                    (HeldWorldQueryBinding identity reference,Just (HeldCompilerWorld facts issued _ _))
                      | identity == worldInputsIdentity facts && reference == issued -> do
                          WorldCellPrefix cursor homes graph dependencies inventories scope inherited state <- readIORef prefixRef
                          let stages = cellInferenceSegments plan
                              offset = sum (map (length . cellPlanItems) (take cursor stages))
                          case (state,drop cursor stages) of
                            (_,[]) -> pure Nothing
                            (WorldStageRendered stage,_) -> pure (Just stage)
                            (WorldStageCompiled _ _,_) -> throwIO CheckedPurposeMismatch
                            (_,current:_) -> do
                              let count = length (cellPlanItems current)
                                  slots = take count (drop offset (worldCellPrepareSlots question))
                                  authored = take count (drop offset (cellPlanItems plan))
                                  items = zipWith (\(ordinal,slot) item ->
                                    HeldWorldCellItem (fromIntegral ordinal) slot
                                      (SHA256.hash (TextEncoding.encodeUtf8 (Text.pack (cellAnalysisSource item)))))
                                    slots authored
                                  earlier = [LocatedImport (CellSourceSpan 1 1 1 1) ("import " ++ snd (plannedOriginalOwner inventory))
                                    InheritedLexicalImport [mkModuleName (snd (plannedOriginalOwner inventory))] | inventory <- inventories]
                                  prologue = cellPlanPrologue current
                                  base = current {cellPlanPrologue=prologue
                                    {prologueImports=inherited ++ earlier ++ prologueImports prologue}}
                                  selected = case state of WorldStageRetry retry -> retry; _ -> base
                              unless (length slots == count && length authored == count)
                                (throwIO WorldCellCorrupt)
                              stage <- renderHeldWorldCellStage parserFlags question selected items offset
                              writeIORef prefixRef (WorldCellPrefix cursor homes graph dependencies inventories scope inherited (WorldStageRendered stage))
                              pure (Just stage)
                    _ -> throwIO WorldCellUnavailable
                compileWorldCell :: forall result. HeldWorldCellAdmission
                  -> PipelineSelection result -> Set.Set SymbolIdentity
                  -> IO (CompletedCompilerResult result)
                compileWorldCell admission@(HeldWorldCellAdmission issuingPhase expected question _ grant executor prefixRef admissionInputs)
                    selection retained = runGuarded (HoldAccess Shared) $ do
                  unless (issuingPhase == phase) (throwIO CheckedPurposeMismatch)
                  requireCompilerExecutorOpen executor
                  held <- readIORef heldWorld
                  case (expected,held) of
                    (HeldWorldQueryBinding identity reference,Just world@(HeldCompilerWorld facts issued _ _))
                      | worldInputsIdentity facts == identity && issued == reference
                        && worldCellPrepareIdentity question == identity
                        && worldCellPrepareRealization question == worldRealizationText reference -> do
                          -- Request binding already parsed and admitted this
                          -- immutable recipe. Consumption rechecks held-world
                          -- liveness but does not reparse the same plan.
                          prefix@(WorldCellPrefix cursor homes graph dependencies inventories scope inherited state) <- readIORef prefixRef
                          stage <- case state of
                            WorldStageRendered value -> pure value
                            _ -> throwIO CheckedPurposeMismatch
                          let current = heldWorldCellStagePlan stage
                              offset = heldWorldCellStageOffset stage
                              purpose = worldCellStagePurpose stage
                          unless (worldPurposeMatchesStage question offset current purpose) (throwIO CheckedPurposeMismatch)
                          when (isJust (candidateManifestFor selection)) (throwIO CheckedPurposeMismatch)
                          selected <- readIORef universe
                          bracket (reflectGhc getSession session) (\original -> reflectGhc (setSession original) session) $ \_ -> do
                            result <- reflectGhc (compileHeldWorldCell requireReady producer selected baseEnv timing interpreterAttempt world grant executor
                              question admissionInputs prefix stage selection retained) session
                              `catch` \failure@(GeneratedInstanceRejection _ rejected) -> do
                                let retry = retryCellInstancePlan rejected current
                                when (retry /= current) $
                                  writeIORef prefixRef (WorldCellPrefix cursor homes graph dependencies inventories scope inherited (WorldStageRetry retry))
                                throwIO failure
                            completion <- maybe (throwIO WorldCellCorrupt) pure (completedCompilerWorldCompletion result)
                            writeIORef prefixRef (WorldCellPrefix cursor homes graph dependencies inventories scope inherited
                              (WorldStageCompiled stage (worldCompilerCompletionDependencies completion)))
                            prepared <- maybe (throwIO CheckedPurposeMismatch) pure
                              (worldPreparedResult selection (completedCompilerResult result))
                            let check = do
                                  requireReady
                                  requireCompilerExecutorOpen executor
                                  WorldCellPrefix _ _ _ _ _ _ _ currentState <- readIORef prefixRef
                                  case currentState of
                                    WorldStageCompiled _ actual
                                      | samePendingWorldDependencies actual (worldCompilerCompletionDependencies completion) ->
                                          readIORef universe
                                    _ -> throwIO CheckedPurposeMismatch
                            case result of
                              CompletedWorldCompilerResult value recovery fence owner _ -> do
                                productIdentity <- issueWorldProductIdentity facts question stage completion
                                let coordinates = WorldNativeCoordinates (worldCellPrepareAdmission question)
                                      (worldInputsIdentityBytes facts) (worldInputsCompilerIdentityBytes facts)
                                      (fromIntegral (heldWorldCellStageOffset stage)) productIdentity
                                    compiled = CompiledWorldStage prepared completion facts coordinates recovery check
                                      (completeWorldCellStage admission prepared completion)
                                pure (CompletedWorldCompilerResult value recovery fence owner (Just compiled))
                              _ -> throwIO WorldCellCorrupt
                    _ -> throwIO WorldCellUnavailable
                completeWorldCellStage (HeldWorldCellAdmission issuingPhase expected question _ _ executor prefixRef _) prepared completion sources outputs certified = runGuarded (HoldAccess Shared) $ do
                  unless (issuingPhase == phase) (throwIO CheckedPurposeMismatch)
                  requireCompilerExecutorOpen executor
                  held <- readIORef heldWorld
                  case (expected,held) of
                    (HeldWorldQueryBinding identity reference,Just (HeldCompilerWorld facts issued _ _))
                      | worldInputsIdentity facts == identity && issued == reference -> do
                          prefix@(WorldCellPrefix _ _ _ _ _ _ _ state) <- readIORef prefixRef
                          stage <- case state of
                            WorldStageCompiled selected pending
                              | samePendingWorldDependencies pending (worldCompilerCompletionDependencies completion) -> pure selected
                            _ -> throwIO CheckedPurposeMismatch
                          advanced <- advanceWorldCellPrefix executor facts question (heldWorldCellStageOffset stage)
                            (heldWorldCellStagePlan stage) prepared completion sources outputs certified prefix
                          writeIORef prefixRef advanced
                    _ -> throwIO WorldCellUnavailable
                commitWorldDependencies (HeldWorldCellAdmission issuingPhase expected question _ _ executor _ _)
                    pending@(PendingWorldDependencies issuingExecutor _ _ _ _ _ _ _) = runGuarded (HoldAccess Shared) $ do
                  unless (issuingPhase == phase && sameCompilerExecutor executor issuingExecutor)
                    (throwIO CheckedPurposeMismatch)
                  requireCompilerExecutorOpen executor
                  held <- readIORef heldWorld
                  case (expected,held) of
                    (HeldWorldQueryBinding identity reference,Just world@(HeldCompilerWorld facts issued _ _))
                      | worldInputsIdentity facts == identity && issued == reference
                        && worldCellPrepareIdentity question == identity
                        && worldCellPrepareRealization question == worldRealizationText reference ->
                          serialized (commitHeldWorldDependencies pending world)
                    _ -> throwIO WorldCellUnavailable
                runOperation :: forall result. Ghc result -> IO result
                runOperation operation = withCompilerTiming ExactInterfaceOperation $ \operationTiming -> runGuarded (HoldAccess Exclusive) $ do
                  requestIdentity <- newTimingRequestIdentity
                  writeIORef operationIdentity requestIdentity
                  writeIORef operationPurpose "helper"
                  -- This capability admits arbitrary Ghc operations. A refusal
                  -- cannot prove that opaque loading left the interpreter intact.
                  writeIORef interpreterAttempt InterpreterMutationPending
                  bracket
                    (reflectGhc getSession session)
                    (\original -> measureCompilerTimingPhase operationTiming ScopeRelease
                      (reflectGhc (setSession original) session))
                    (\_original -> do
                      borrowed <- measureCompilerTimingPhase operationTiming DeclarationSetup $ do
                        retainedUniverse <- readIORef universe
                        current <- readIORef active
                        forkExactContextWithPackageFacts (universePackageFinder retainedUniverse)
                          (maybe (universeBootEnvironment retainedUniverse) activeEnvironment current)
                      result <- measureCompilerTimingPhase operationTiming DeclarationBody $ reflectGhc (setSession (borrowed
                        {hsc_hooks=hsc_hooks baseEnv,hsc_logger=hsc_logger baseEnv}) >> operation) session
                      -- Package cells are shared by the fixed boot owner. The
                      -- helper's HOME table, graph and Finder stay private.
                      pure result)
                -- These resources must settle even when interpreter recovery
                -- failed. Its actual Completion blocks dependent backing release.
                settleScopeResources :: Maybe (Completion ()) -> IO ()
                settleScopeResources recovery = serialized $ do
                  retained <- readIORef heldWorld
                  stillHeld <- maybe (pure False) (borrowedExcept (Just ownerThread)) retained
                  selected <- readIORef universe
                  let uncached = case retained of
                        _ | stillHeld -> []
                        Just world@(HeldCompilerWorld facts reference _ _) ->
                          case lookupCompilerWorld (worldInputsIdentity facts) (universeWorlds selected) of
                            Just (HeldCompilerWorld _ issued _ _) | issued == reference -> []
                            _ -> [world]
                        Nothing -> []
                  restored <- attemptReleases
                    [(CompilerScopeRestore, writeIORef heldWorld Nothing)
                    ,(CompilerScopeRestore, writeIORef active Nothing)
                    ,(CompilerScopeRestore, restoreBase)]
                  let initialFailures = maybe [] (asCleanupFailures CompilerScopeRestore) recovery ++ restored
                  endObservations <- attemptReleases
                    [(CompilerScopeRestore, do
                        let event
                              | not (null initialFailures) = WorldHeldEndQuarantined
                              | null uncached = WorldHeldEndRetained
                              | otherwise = WorldHeldEndRetiring
                        observeCompilerWorld timing selected event (worldInputsIdentity facts) (worldRealizationText reference) (Just world))
                    | world@(HeldCompilerWorld facts reference _ _) <- maybe [] pure retained]
                  -- Oversize/nonresident worlds remain active through actual
                  -- scope release. A failed restore keeps backing with the
                  -- worker namespace for confirmed-reap cleanup instead.
                  backingFailures <- if null initialFailures && null endObservations then attemptReleases
                    [(CompilerScopeRestore,retireCompilerWorldBacking timing universe world) | world <- uncached]
                    else pure []
                  completed <- captureCompletion (pure ())
                  finishCompletion (appendCleanupFailures completed
                    (initialFailures ++ endObservations ++ backingFailures))
                -- Ordinary cleanup cannot repair an earlier poisoned resident.
                -- Its successful result leaves admission state unchanged.
                finishOrdinaryScope recovery = do
                  settled <- captureCompletion (settleScopeResources recovery)
                  case completionResult settled of
                    BodySucceeded () -> pure ()
                    _ -> writeIORef availability ResidentPoisoned
                  finishCompletion settled
                -- Only this operation performs interrupted interpreter recovery
                -- and restores resident admission after every release confirms.
                -- The per-scope phase remains Closed throughout.
                finishInterruptedScope = do
                  writeIORef availability ResidentPoisoned
                  recovery <- captureCompletion $ do
                    failures <- attemptReleases
                      [(CompilerScopeRestore, recoverCompilerInterpreter interpreter baseEnv True)
                      ,(CompilerScopeRestore, do
                          purpose <- readIORef operationPurpose
                          identity <- readIORef operationIdentity
                          emitReuse timing (ReuseContext identity purpose)
                            NativeImage ReuseEpochRotated Recovery Nothing 1 Nothing)]
                    completed <- captureCompletion (pure ())
                    finishCompletion (appendCleanupFailures completed failures)
                  settled <- captureCompletion (settleScopeResources (Just recovery))
                  case completionResult settled of
                    BodySucceeded () -> writeIORef availability ResidentBusy
                    _ -> pure ()
                  finishCompletion settled
                finish = do
                  writeIORef phase CompilerClosed
                  recovery <- atomicModifyIORef' pendingRecovery (\pending -> (Nothing,pending))
                  case recovery of
                    -- A failed guarded transition leaves CompilerFailed, so no
                    -- later operation can overwrite this actual assessment.
                    -- It controls custody and reports once, even if caught.
                    Just _ -> finishOrdinaryScope recovery
                    Nothing -> do
                      cancelled <- readIORef interrupted
                      mutation <- readIORef interpreterAttempt
                      if cancelled && (mode == SingleSession || mutation == InterpreterMutationPending)
                        then finishInterruptedScope
                        else do
                          when cancelled (writeIORef availability ResidentBusy)
                          finishOrdinaryScope Nothing
            let nativeProvenance = do
                  requireReady
                  case (producer,packageAssociation) of
                    (Just (CompilerProducerIdentity compiler),Just association) ->
                      pure (NativeProductProvenance compiler (servicePackageProfile association))
                    _ -> throwIO NativeProductConfigurationUnavailable
            withCompletionRelease CompilerScopeRestore (pure ()) (const finish)
              (const (captureCompletion (action (CompilerScope compile compileCompleted readScope ensureWorld readHeldWorld queryWorld planWorldCell validateWorldCell prepareWorldCellStage compileWorldCell commitWorldDependencies runOperation nativeProvenance parserFlags mode)))))
              >>= finishCompletion
          acquire ownerThread availability = do
            caller <- myThreadId
            unless (caller == ownerThread) (throwIO CompilerTransactionWrongThread)
            previous <- atomicModifyIORef' availability $ \state ->
              (if state == ResidentAvailable then ResidentBusy else state,state)
            case previous of
              ResidentAvailable -> do
                -- A nested lease cannot wait on a gate held by this thread.
                ref <- newIORef Nothing
                acquired <- atomicModifyIORef' borrowers $ \active ->
                  if Map.member caller active then (active,False)
                  else (Map.insert caller ref active,True)
                unless acquired (throwIO CompilerTransactionBusy)
                pure ref
              ResidentBusy -> throwIO CompilerTransactionBusy
              ResidentPoisoned -> throwIO CompilerTransactionPoisoned
              ResidentClosed -> throwIO CompilerTransactionReleased
          release session availability ownerThread _ = do
            atomicModifyIORef' borrowers (\active -> (Map.delete ownerThread active,()))
            state <- readIORef availability
            when (state == ResidentPoisoned) (writeIORef resident ResidentPoisoned)
            when (state == ResidentBusy) $ do
              writeIORef availability ResidentPoisoned
              reflectGhc (setSession baseEnv) session
              writeIORef availability ResidentAvailable
      in withCompletionRelease CompilerScopeRestore (pure ())
        (\() -> do
          writeIORef resident ResidentClosed
          forM_ (hsc_interp baseEnv) retireCompilerInterpreter)
        (const (captureCompletion (useRequests dispatch))) >>= finishCompletion

-- | Auxiliary exact-interface operations borrow the same resident owner. Home
-- visibility starts empty; installed-package facts retain their matched closure.
withScopedExactInterfaceTransaction :: CompilerScope -> [FilePath] -> (ExactInterfaceOperations -> IO a) -> IO a
withScopedExactInterfaceTransaction compiler includes use =
  use (exactInterfaceOperations (scopedRunGhc compiler) includes)

selectRecoveryWorkspace
  :: Bool -> HscEnv -> PackageRecoveryOwner -> [(Module,HomeRecoverySlice)] -> IO RecoveryWorkspace
selectRecoveryWorkspace timing _ packageOwner selected = timeDetailPhase timing "compile" "recovery_cache_selection" $ do
  checkpoint <- readPackageRecovery packageOwner
  selectCompilerRecoveryFromCheckpoint timing checkpoint selected

selectCompilerRecoveryFromCheckpoint :: Bool -> PackageRecoveryCheckpoint -> [(Module,HomeRecoverySlice)] -> IO RecoveryWorkspace
selectCompilerRecoveryFromCheckpoint timing checkpoint@(PackageRecoveryCheckpoint packages packageSnapshot _ _) selected = do
  homes <- forM selected $ \(owner,HomeRecoverySlice issued basis snapshot) -> do
    unless (owner == issued && samePackagePreparationContext packages basis) (throwIO WorldCellCorrupt)
    pure snapshot
  emitCount timing "recovery_cache_selection.home_owners" (fromIntegral (length selected))
  emitCount timing "recovery_cache_selection.contexts" (fromIntegral (length homes))
  thawRecoverySnapshot checkpoint (foldl' mergeRecoverySnapshots packageSnapshot homes)

sourceReuseAdmitted :: PipelineVariant -> Maybe SessionScope -> Bool
sourceReuseAdmitted variant session = case pvExactScope variant of
  Just scope -> case exactReuseAdmission scope session of
    ScopeAuthenticatedValueInputs -> True
    UnsealedSessionValueInputs -> False
  Nothing -> null (pvDownsweepExcludes variant)

residentCompileOne
  :: IO () -> Maybe CompilerProducerIdentity -> PipelineSelection result -> Set.Set SymbolIdentity
  -> CompilerUniverse -> IORef (Maybe ActiveCompilerAttempt) -> IORef InterpreterAttemptState
  -> HscEnv -> DynFlags -> Bool -> Word64 -> CompilePurpose -> Maybe SessionScope
  -> FilePath -> RequestDirectory -> [FilePath] -> Maybe FilePath -> Ghc (CompletedCompilerResult result)
residentCompileOne guard producer selection retained universe active interpreterAttempt baseEnv baseFlags timing requestIdentity requestedPurpose mscope path directory includes products = do
  purpose <- either (liftIO . throwIO) pure (normalizeCompilePurpose requestedPurpose)
  sessionT0 <- monotonicTime
  resources <- beginResourceTiming timing
  selected <- liftIO $ case mscope of
    Just scope | isSessionScopeActive scope -> sessionVariant purpose scope
    _ -> normalVariant purpose
  let variant = selected {pvCompilerProducer=producer}
      policy = retainedContext retained
      admitted = sourceReuseAdmitted variant mscope
      incarnation = mscope >>= ssIncarnation
      localIncarnation owner
        | isJust (parseSessionModule (moduleNameString (moduleName owner))) = incarnation
        | otherwise = Nothing
      originals = exactModuleDigests (pvExactScope variant)
  configureSearch <- liftIO (compileSearchFlags variant directory includes baseFlags)
  candidates <- liftIO $ traverse captureCandidateManifest (candidateManifestFor selection)
  versions <- liftIO (readIORef (universeOrdinaryVersions universe))
  borrowed <- liftIO (forkExactContextWithPackageFacts (universePackageFinder universe)
    (universeBootEnvironment universe))
  initialEpoch <- liftIO (compilerInterpreterEpoch <$> readIORef (universeInterpreter universe))
  -- Only currently admitted original nodes become initially visible. Fresh
  -- source nodes are installed after this graph's dependency validation.
  let originalNodes = Map.fromList [(owner,node)
        | scope <- maybe [] pure (pvExactScope variant)
        , (artifact,_,_) <- scopeInterfaces scope
        , let owner = mkModule (stringToUnit (exactUnit artifact)) (mkModuleName (exactModule artifact))
        , Just digest <- [Map.lookup (exactUnit artifact,exactModule artifact) originals]
        , Just node <- [Map.lookup (owner,digest,localIncarnation owner) (ordinaryOriginalVersions versions)]]
      initialHomes = foldr (\node homes ->
          let home =
                if completedOriginalEpoch node == initialEpoch then completedOriginalHome node
                  else withoutBytecode (completedOriginalHome node)
          in addToHpt homes (moduleName (mi_module (hm_iface home))) home)
        emptyHomePackageTable (Map.elems originalNodes)
      attempt = installRetainedUnfoldingsPlugin policy
        ((hscUpdateHPT (const initialHomes) borrowed)
          {hsc_hooks=hsc_hooks baseEnv,hsc_logger=hsc_logger baseEnv})
      flags = configureBuildProducts baseFlags products . configureSearch
  memo <- liftIO (newIORef Map.empty)
  cache <- liftIO newIfaceCache
  initialRecovery <- liftIO (selectRecoveryWorkspace timing baseEnv (universeRecovery universe) [])
  recoveryRef <- liftIO (newIORef initialRecovery)
  let activateRecovery sourceNodes = do
        -- The graph has selected exactly one immutable version of each owner.
        -- Package facts have the fixed universe identity; home facts are copied
        -- only from the matching version's own completed recovery context.
        selected <- selectRecoveryWorkspace timing baseEnv (universeRecovery universe)
          ([(owner,completedOriginalRecovery node) | (owner,node) <- Map.toList originalNodes]
           ++ [(owner,completedModuleRecovery node) | (owner,node) <- Map.toList sourceNodes])
        caches <- withPreviewSharing universe (pvExactScope variant) selected
        writeIORef recoveryRef caches
        writeIORef active (Just (ActiveCompilerAttempt attempt))
        pure caches
  setSession (hscUpdateFlags flags attempt {hsc_targets=[]})
  result <- runCompileCycle selection
    (TransactionCycle cache memo candidates
      (ordinarySourceVersions versions) Map.empty noWorldCanonicalRecovery
      activateRecovery (universeInterpreter universe) (universePackageFinder universe) interpreterAttempt)
    policy incarnation timing requestIdentity sessionT0 resources variant path
  final <- getSession
  targetOwner <- liftIO (targetModuleFor variant (hsc_mod_graph final) path)
  recovery <- liftIO (readIORef recoveryRef)
  recoverySnapshot <- liftIO (freezeRecoverySnapshot recovery)
  let context = ActiveCompilerAttempt final
  snapshot <- liftIO (readIORef memo)
  let admittedSnapshot = admittedSourceMemoSnapshot variant final snapshot
  -- Commit after the complete compiler operation. Failed/cancelled targets or
  -- partial dependency additions never enter this inventory.
  epoch <- liftIO (compilerInterpreterEpoch <$> readIORef (universeInterpreter universe))
  -- Validate the retained dependency closure without publishing its request
  -- environment. SOURCE backedges may keep the target HMI in this closure.
  closed <- liftIO (retainClosedHomeContext (universePackageFinder universe) (Just targetOwner) final)
  let completedHomes = hsc_HPT closed
  sourceNodes <- liftIO $ Map.fromListWith Map.union <$> forM
    [entry | entry <- Map.elems admittedSnapshot
      , payloadOwner (gmePayload entry) /= targetOwner] (\entry -> do
        let owner = payloadOwner (gmePayload entry)
            products = maybe [] (\product' -> [product' | preparedSiteDependenciesEquivalent
              (productPrepared product') (productPrepared product')]) (payloadProduct (gmePayload entry))
        node <- issueCompletedModuleVersion completedHomes entry (compilerPackagePreparation recovery) recoverySnapshot epoch products
        pure (owner,singleModuleVersion node))
  let originalVersions = Map.fromList [((owner,digest,localIncarnation owner),
          CompletedOriginalVersion home (selectHomeRecoverySlice (compilerPackagePreparation recovery) recoverySnapshot owner []) epoch)
        | scope <- maybe [] pure (pvExactScope variant), (artifact,_,_) <- scopeInterfaces scope
        , let owner = mkModule (stringToUnit (exactUnit artifact)) (mkModuleName (exactModule artifact))
        , Just digest <- [Map.lookup (exactUnit artifact,exactModule artifact) originals]
        , Just home <- [lookupHpt completedHomes (moduleName owner)]
        , mi_module (hm_iface home) == owner]
  pending <- liftIO $ do
    evictCompilerRecovery recovery (== targetOwner)
    writeIORef active (Just context)
    newPendingRecoveryPublication guard $ do
      snapshot <- freezeRecoverySnapshot recovery
      packageCommit <- preparePackageRecoveryPublication (universeRecovery universe) recovery snapshot
      let packages = compilerPackagePreparation recovery
          refreshedSources = Map.map (Map.map (Map.map (refreshModuleRecovery packages snapshot))) sourceNodes
          refreshedOriginals = Map.map (refreshOriginalRecovery packages snapshot) originalVersions
      _ <- evaluate (Map.size refreshedSources + Map.size refreshedOriginals)
      current <- readIORef (universeOrdinaryVersions universe)
      let nextSources = mergeWorldModuleVersions refreshedSources (ordinarySourceVersions current)
          nextOriginals = if admitted then Map.unionWith preferOriginalVersion
              refreshedOriginals (ordinaryOriginalVersions current)
              else ordinaryOriginalVersions current
      _ <- evaluate (Map.size nextSources + Map.size nextOriginals)
      next <- evaluate (OrdinaryVersions nextSources nextOriginals)
      emitCount timing "original_inputs.context_variants_before" (fromIntegral (Map.size (ordinaryOriginalVersions current)))
      emitCount timing "original_inputs.context_variants_selected" (fromIntegral (Map.size refreshedOriginals))
      pure $ do
        packageCommit
        writeIORef (universeOrdinaryVersions universe) next
  pure (CompletedOrdinaryCompilerResult result recovery guard pending)

memoIssuer :: GutsMemoEntry -> CaptureIssuer
memoIssuer entry = captureIssuer (payloadFinalized payload) (moduleFactPackageImports (payloadFacts payload))
  where payload = gmePayload entry

sameModuleIssuer :: CompletedModuleVersion -> CompletedModuleVersion -> Bool
sameModuleIssuer left right = completedModuleEpoch left == completedModuleEpoch right
  && memoIssuer (completedModuleEntry left) == memoIssuer (completedModuleEntry right)

hasLoadedCode :: HomeModInfo -> Bool
hasLoadedCode = not . null . homeLinkables

-- A transaction can hold several completions and publish them in any order.
-- Interpreter rotations retire earlier linkables. Only results from the
-- same lifetime may contribute to each other's recovery.
mergeInLatestEpoch :: (a -> Word64) -> (a -> a -> a) -> a -> a -> a
mergeInLatestEpoch epoch combine incoming previous = case compare (epoch incoming) (epoch previous) of
  LT -> previous
  GT -> incoming
  EQ -> combine incoming previous

preferModuleVersion :: CompletedModuleVersion -> CompletedModuleVersion -> CompletedModuleVersion
preferModuleVersion = mergeInLatestEpoch completedModuleEpoch mergeSourceVersion

mergeSourceVersion :: CompletedModuleVersion -> CompletedModuleVersion -> CompletedModuleVersion
mergeSourceVersion incoming previous
  | sameIssuer = selected
      { completedModuleRecovery=mergeHomeRecovery products
          (completedModuleRecovery previous) (completedModuleRecovery incoming)
      , completedModuleProducts=products
      , completedModuleCapture=completedModuleCapture previous <|> completedModuleCapture incoming }
  | otherwise = selected
  where
    -- Equal memo validity does not identify the HMI knot. Recovery,
    -- executable alternatives and the capture move with their issuer.
    sameIssuer = sameModuleIssuer incoming previous
    products = foldl' addProduct (completedModuleProducts previous) (completedModuleProducts incoming)
    selected
      | hasLoadedCode (completedModuleHome incoming)
          && not (hasLoadedCode (completedModuleHome previous)) = incoming
      | isJust (payloadProduct (gmePayload (completedModuleEntry incoming)))
          && isNothing (payloadProduct (gmePayload (completedModuleEntry previous))) = incoming
      | otherwise = previous
    addProduct existing product'
      | not (preparedSiteDependenciesEquivalent (productPrepared product') (productPrepared product')) = existing
      | any (equivalent (productPrepared product') . productPrepared) existing = existing
      | otherwise = existing ++ [product']
    equivalent a b = preparedSourcePreparation a == preparedSourcePreparation b
      && preparedSiteDependenciesEquivalent a b

preferOriginalVersion :: CompletedOriginalVersion -> CompletedOriginalVersion -> CompletedOriginalVersion
preferOriginalVersion = mergeInLatestEpoch completedOriginalEpoch mergeOriginalRecovery
  where
    -- One admitted digest can acquire different components in separate
    -- completions. Choosing its loaded interface cannot choose its coverage.
    mergeOriginalRecovery incoming previous = selected
      { completedOriginalRecovery=mergeHomeRecovery []
          (completedOriginalRecovery previous) (completedOriginalRecovery incoming) }
      where
        selected
          | hasLoadedCode (completedOriginalHome incoming) && not (hasLoadedCode (completedOriginalHome previous)) = incoming
          | otherwise = previous

-- Keep all compatible loaded code, including inactive private graphs. Only a
-- same-owner executable replacement invalidates that owner and its retained
-- dependents. Foreign/object parts need an external epoch rotation because
-- GHC's dynamic unload leaves their symbols resident.
activateCompilerInterpreter
  :: IORef CompilerInterpreterState
  -> Map.Map Module CompilerExecutableContext -> Set.Set Module -> HscEnv -> IO ()
activateCompilerInterpreter versions selected recompiled env = forM_ (hsc_interp env) $ \interp -> do
  loaded <- Linker.getLoaderState interp
  state <- readIORef versions
  let known = compilerLoadedExecutables state
      linkables = maybe [] (\state -> moduleEnvElts (Linker.objs_loaded state)
        ++ moduleEnvElts (Linker.bcos_loaded state)) loaded
      homes = Map.fromList [(mi_module (hm_iface home),home) | home <- eltsHpt (hsc_HPT env)]
      wanted owner = maybe [] homeLinkables (Map.lookup owner homes)
      native linkable = not (null (linkableObjs linkable) && null (linkableLibs linkable))
      stampConflict linkable = case filter ((== native linkable) . native)
          (wanted (linkableModule linkable)) of
        [] -> False
        candidates -> all ((/= linkableTime linkable) . linkableTime) candidates
      versionConflict owner current = case Map.lookup owner known of
        Just previous -> executableVersion previous /= executableVersion current
        -- A loaded home symbol without a recorded completed seal cannot be
        -- authenticated by equal timestamps. Package code has a fixed universe.
        Nothing -> any ((== owner) . linkableModule) linkables
      changed = Set.fromList
        ([owner | (owner,current) <- Map.toList selected, versionConflict owner current]
         ++ [linkableModule linkable | linkable <- linkables
            , stampConflict linkable || linkableModule linkable `Set.member` recompiled])
      stale = reverseDependencyClosure (Map.map executableDependencies known) changed
      incompatible = any (\linkable -> linkableModule linkable `Set.member` stale && native linkable) linkables
      keep = filter ((`Set.notMember` stale) . linkableModule) linkables
  if incompatible
    then retireCompilerInterpreter interp >> writeIORef versions
      (CompilerInterpreterState (compilerInterpreterEpoch state + 1) Map.empty)
    else do
      -- An uninitialised or unchanged loader needs no unload. Calling
      -- unload on an empty state would initialise and preload the interpreter.
      when (isJust loaded && not (Set.null stale)) (Linker.unload interp env keep)
      modifyIORef' versions (\previous -> previous
        {compilerLoadedExecutables=Map.withoutKeys (compilerLoadedExecutables previous) stale})

withoutBytecode :: HomeModInfo -> HomeModInfo
withoutBytecode home = home
  {hm_linkable=(hm_linkable home) {homeMod_bytecode=Nothing}}

homeLinkables :: HomeModInfo -> [Linkable]
homeLinkables home = catMaybes
  [homeMod_bytecode (hm_linkable home),homeMod_object (hm_linkable home)]

recordCompilerInterpreter
  :: IORef CompilerInterpreterState
  -> Map.Map Module CompilerExecutableContext -> HscEnv -> IO ()
recordCompilerInterpreter versions selected env = forM_ (hsc_interp env) $ \interp -> do
  loaded <- Linker.getLoaderState interp
  let owners = Set.fromList (maybe [] (map linkableModule . (\state ->
        moduleEnvElts (Linker.objs_loaded state) ++ moduleEnvElts (Linker.bcos_loaded state))) loaded)
  -- No partial/failed owner enters this completed interpreter inventory.
  modifyIORef' versions (\state -> state
    {compilerLoadedExecutables=Map.union (Map.restrictKeys selected owners) (compilerLoadedExecutables state)})

-- Retiring an epoch also retires its process and pipe. GHC's stopInterp
-- sends Shutdown and clears status, but leaves process reaping to its caller.
retireCompilerInterpreter :: Interp -> IO ()
retireCompilerInterpreter interp = mask $ \restore -> do
  case interpInstance interp of
    ExternalInterp (ExtIServ server) -> do
      previous <- readMVar (interpStatus server)
      case previous of
        InterpPending -> pure ()
        InterpRunning instance' -> do
          let process = instProcess instance'
              pipe = interpPipe process
              close handle = hClose handle `catch` \(_ :: IOException) -> pure ()
              reap = do
                exited <- timeout 2000000 (waitForProcess (interpHandle process))
                case exited of
                  Just _ -> pure ()
                  Nothing -> do
                    terminateProcess (interpHandle process)
                    stopped <- timeout 2000000 (waitForProcess (interpHandle process))
                    unless (isJust stopped) (throwIO CompilerTransactionPoisoned)
              shutdown = do
                -- A broken protocol must still release this exact process.
                stopped <- try (restore (timeout 2000000 (stopInterp interp)))
                  :: IO (Either SomeException (Maybe ()))
                reap
                modifyMVar_ (interpStatus server) (const (pure InterpPending))
                case stopped of
                  Left failure | Just (_ :: SomeAsyncException) <- fromException failure -> throwIO failure
                  _ -> pure ()
          shutdown `finally` (close (pipeRead pipe) >> close (pipeWrite pipe))
    _ -> throwIO CompilerTransactionPoisoned
  modifyMVar_ (Linker.loader_state (interpLoader interp)) (const (pure Nothing))
  purgeLookupSymbolCache interp

recoverCompilerInterpreter :: IORef CompilerInterpreterState -> HscEnv -> Bool -> IO ()
recoverCompilerInterpreter _ _ False = pure ()
recoverCompilerInterpreter versions env True = do
  -- LoaderState can have rolled back after physical loading. Retire the
  -- process from the typed unsettled boundary, independent of its registry.
  forM_ (hsc_interp env) retireCompilerInterpreter
  modifyIORef' versions (\state -> CompilerInterpreterState
    (compilerInterpreterEpoch state + 1) Map.empty)

-- Protected requests use their complete admitted search order. GHC's boot
-- defaults (including the worker CWD) are not additional source authority.
-- Materialize GHC's ordinary base roots (including ".") so Finder and
-- dependency evidence see the same search. GHC also uses workingDirectory
-- for relative preprocessor flags. Sealed scopes supply their exact roots.
compileSearchFlags :: PipelineVariant -> RequestDirectory -> [FilePath] -> DynFlags -> IO (DynFlags -> DynFlags)
compileSearchFlags variant directory requested base = case pvExactScope variant >>= scopeIncludePaths of
  Nothing -> pure $ \flags -> flags
    { importPaths = nub (map (resolveRequestPath directory) (importPaths base) ++ requested)
    , workingDirectory = requestWorkingDirectory directory }
  Just admitted -> do
    unless (requested == admitted) (throwIO SearchInputsChanged)
    pure $ \flags -> flags {importPaths=admitted}

-- | Record target-module warnings for successful results and all source errors
-- for the shared load barrier. GHC can report a fatal warning from
-- 'load'' only through the logger and return 'Failed'; preserving it here
-- prevents the barrier from losing the source diagnostic or treating it as a
-- worker failure. Dependency errors retain their original paths and spans.
--
-- Only the outer collector records errors. Target warnings are collected at
-- the actual target summary's diagnostic phase, never selected by filenames.
-- Logical parser coordinates and authored LINE labels remain unchanged.
-- Rendered with 'mkLocMessage', the same formatter GHC's default log action
-- uses, so the text carries the familiar @Expr.hs:<line>:<col>: warning:
-- ...@ shape callers already parse compile errors out of. Delegates to
-- `fallback` unconditionally so normal stderr printing is unaffected — this
-- only ADDS a capture, it never suppresses.
data DiagnosticCollection = SourceErrors | TargetWarnings deriving Eq

-- This action is entered only after the target's actual summary is selected.
-- Restore just the logger so parser/refinement session changes survive.
withTargetWarningCollector :: FilePath -> IORef [(String,Diag)] -> IORef [Diag] -> Ghc value -> Ghc value
withTargetWarningCollector targetPath warnings errors action = reifyGhc $ \session -> bracket
  (reflectGhc (hsc_logger <$> getSession) session)
  (\logger -> reflectGhc (getSession >>= \env -> setSession env {hsc_logger=logger}) session)
  (const (reflectGhc (pushLogHookM (diagnosticCollectorHook TargetWarnings targetPath warnings errors) >> action) session))

diagnosticCollectorHook
  :: DiagnosticCollection -> FilePath -> IORef [(String, Diag)] -> IORef [Diag] -> LogAction -> LogAction
diagnosticCollectorHook collection targetPath warningRef errorRef fallback flags msgClass srcSpan msg = do
  let renderedRaw = renderWithContext defaultSDocContext (mkLocMessage msgClass srcSpan msg)
      rendered = Text.unpack $ Text.replace (Text.pack targetPath)
        (Text.pack (takeFileName targetPath)) (Text.pack renderedRaw)
      structured severity = Diag
        { dFile = spanOf srcSpan
        , dSeverity = severity
        , dMessage = renderWithContext defaultSDocContext msg
        }
  case msgClass of
    MCDiagnostic SevWarning _ _ | collection == TargetWarnings ->
      atomicModifyIORef' warningRef (\warnings -> ((rendered, structured DiagWarning) : warnings, ()))
    MCDiagnostic SevError _ _ | collection == SourceErrors ->
      atomicModifyIORef' errorRef (\errors -> (structured DiagError : errors, ()))
    _ -> pure ()
  fallback flags msgClass srcSpan msg

-- Boot establishes the package and x86_64-linux target policy before GHC unit
-- initialization. Runtime primops use that target on every host. Do not mix
-- host platform constants into genericPlatform or reapply it after GHC has
-- initialized the target constants.
extractionDynFlags :: DynFlags -> [FilePath] -> DynFlags
extractionDynFlags dflags includes = canonicalizeDFlags dflags
  { importPaths = importPaths dflags ++ includes
  -- The selected libdir supplies the global database. Producer identity binds
  -- its path; package reuse requires a retained consumed-source owner.
  -- GHC stores database flags in reverse command-line order. Clearing first
  -- removes both user databases and ambient GHC_PACKAGE_PATH entries before
  -- the initial setSessionDynFlags loads any package interfaces.
  , packageDBFlags = [PackageDB GlobalPkgDb, ClearPackageDBs]
  , packageFlags = packageFlags dflags
      ++ [ExposePackage "-package ghc" (PackageArg "ghc")
                        (ModRenaming True [])]
  , targetPlatform = genericPlatform
  , sseVersion = Nothing
  , bmiVersion = Nothing
  , avx = False
  , avx2 = False
  , avx512cd = False
  , avx512er = False
  , avx512f = False
  , avx512pf = False
  }

-- | Direct compiler outputs to a request-owned persistent directory so GHC's
-- recompilation checker can reuse unchanged interfaces. A missing directory
-- leaves the caller's baseline flags unchanged.
configureBuildProducts :: DynFlags -> Maybe FilePath -> DynFlags -> DynFlags
configureBuildProducts baseline mDir dflags = case mDir of
    Nothing  -> resetWriteInterface
      { hiDir = hiDir baseline
      , objectDir = objectDir baseline
      }
    Just dir -> (`gopt_set` Opt_WriteInterface) dflags
      { hiDir = Just dir
      , objectDir = Just dir
      }
  where
    resetWriteInterface
      | gopt Opt_WriteInterface baseline = gopt_set dflags Opt_WriteInterface
      | otherwise = gopt_unset dflags Opt_WriteInterface

-- | Whether a finalized interface must enter the current HPT for a later
-- importer. Every durable owner retains its interface even without an importer.
needsPreparedInterface :: HomeInterfaceUse -> Bool
needsPreparedInterface HomeInterfaceLeaf = False
needsPreparedInterface _ = True

registerPreparedInterface :: Bool -> Word64 -> InterfaceReuse -> HomeInterfaceUse
  -> ModuleFront -> ModGuts
  -> Ghc (Integer, FinalizedModule)
registerPreparedInterface timing requestId interfaceReuse interfaceUse front simplified = do
  let modSum = mfSummary front
      tcGblEnv = mfTcGblEnv front
      hscEnv = mfHscEnv front
  ((cgGuts, modDetails), tidyMs) <- timeSection $ liftIO $ hscTidy hscEnv simplified
  liftIO $ emitModuleInterfaceTiming timing (moduleNameString (ms_mod_name modSum))
    "module_interface" "tidy" tidyMs
  (iface0, ifaceMs) <- liftIO $ measureModuleInterface timing requestId
    (moduleNameString (ms_mod_name modSum)) SessionRegistrationInterface interfaceReuse $
      mkFullIface hscEnv (force (mkPartialIface hscEnv (cg_binds cgGuts) modDetails
        modSum (tcg_import_decls tcGblEnv) simplified)) Nothing Nothing NoStubs []
  let iface = set_mi_extra_decls Nothing iface0
      hmi = HomeModInfo iface modDetails emptyHomeModInfoLinkable
  when (needsPreparedInterface interfaceUse) $
    installPreparedInterface (ms_mod_name modSum) hmi
  finalized <- liftIO (newFinalizedModule hscEnv hmi cgGuts)
  pure (tidyMs + ifaceMs, finalized)

-- GHC Make may have retied a reused SOURCE interface against this attempt's
-- current target. Validate its exact installed owner without replacing its
-- details knot or executable capacity with the earlier finalized payload.
requireLoadedMemoHome :: ModSummary -> GutsMemoEntry -> Ghc ()
requireLoadedMemoHome summary entry = do
  current <- getSession
  home <- liftIO (requireCompletedModuleHome (hsc_HPT current) entry)
  unless (mi_module (hm_iface home) == ms_mod summary
      && mi_hsc_src (hm_iface home) == ms_hsc_src summary) $
    liftIO (throwIO (CompletedModuleHomeMismatch (ms_mod summary)))

-- Keep request-local executable state out of the reusable prepared memo.
installPreparedInterface :: ModuleName -> HomeModInfo -> Ghc ()
installPreparedInterface name hmi = do
  current <- getSession
  let linkable = maybe emptyHomeModInfoLinkable hm_linkable
        (lookupHpt (hsc_HPT current) name)
      skinny = hmi { hm_iface = set_mi_extra_decls Nothing (hm_iface hmi)
                   , hm_linkable = linkable }
  setSession (hscUpdateHPT (\hpt -> addToHpt hpt name skinny) current)

-- | Ordinary compilation has no value injection and selects prepared STG
-- from the pre-optimization Core reference closure.
normalVariant :: CompilePurpose -> IO PipelineVariant
normalVariant purpose = do
  let effectivePurpose = originalPurpose purpose
  case effectivePurpose of
    HostActivationPreviewCompile {} -> fail "activation preview requires its sealed session admission"
    _ -> pure ()
  captureRoute <- importCaptureRoute purpose
  pure PipelineVariant
   { pvLabel = "runPipeline"
   , pvPurpose = purpose
   , pvExactScope = Nothing
   , pvSourceRoute = FilesystemRoute
   , pvWorldOriginalBindings = Map.empty
   , pvWorldCompletedDependencies = Nothing
   , pvDependencyBasis = Nothing
   , pvWorldOperand = Nothing
   , pvHostBindingTypeInputs = \_ -> pure []
   , pvCompilerProducer = Nothing
   , pvImportCapture = captureRoute
   , pvGeneratedInstanceCheck = generatedInstanceRecipe purpose
   , pvDownsweepExcludes = []
   , pvTransformParsed = \_ _ -> transformFor purpose
   , pvPlan = \_worldSources _compilerViewDirectory _timing _targetName _observation modGraphRaw _selectedExact _resolved -> pure PhaseEnvironmentPlan
      { pepLoadGraph = modGraphRaw
      , pepSummaries =
          [ ms | ModuleNode _ ms <- flattenSCCs (topSortModuleGraph True modGraphRaw Nothing) ]
        -- 'runPipeline' (single-shot eval) always compiles a target named
        -- @result@; a resident turn without prior bindings can also land on
        -- this variant while its template names @__result@. Try both, in that
        -- order.
      , pepKeepPrivateResult = effectivePurpose == OriginalDeclarationCompile
      , pepResultBinders = [scaffoldOutputBase, scaffoldTargetName]
      , pepRegime = OrdinaryPhaseEnvironment
      }
  }

-- A retained compiler module owns a canonical artifact, not a native product
-- or permission to import it lexically. The graph exists only for GHC linking.
data RetainedCompilerModule = RetainedCompilerModule
  { retainedCompilerArtifact :: ExactIfaceArtifact
  , retainedCompilerAdmission :: CanonicalInterfaceAdmission
  , retainedCompilerSummary :: ModSummary
  , retainedCompilerDependencies :: [NodeKey]
  }

data FinalizedExecutionFailure
  = FinalizedExecutionOwnerMissing (String, String)
  | FinalizedExecutionDuplicateOwner (String, String)
  | FinalizedExecutionInterfaceMismatch (String, String)
  | FinalizedExecutionDependencyMismatch (String, String) (String, String)
  | FinalizedExecutionCycle (String, String)
  | FinalizedExecutionCoreMissing (String, String)
  | FinalizedExecutionHomeMissing (String, String)
  deriving (Eq, Show)

instance Exception FinalizedExecutionFailure

data PlannedExactExecution
  = SourceExactExecution ExactExecutionPlan
  | InstalledExactExecution ExactExecutionPlan InstalledLexicalInterfaces

exactExecutionPlan :: PlannedExactExecution -> ExactExecutionPlan
exactExecutionPlan (SourceExactExecution plan) = plan
exactExecutionPlan (InstalledExactExecution plan _) = plan

data ExactExecutionPlan = ExactExecutionPlan
  { executionLoadGraph :: ModuleGraph
  , executionOriginalModules :: [RetainedCompilerModule]
  , executionFreshProviders :: [ModSummary]
  , executionLinkGraph :: ModuleGraph
  }

-- Canonical interface/Core selection is independent of optional source replay
-- recipes. Dependencies are selected only through admitted interface seals.
data RetainedCompilerArtifact = RetainedCompilerArtifact
  { retainedCompilerInterface :: ExactIfaceArtifact
  , retainedArtifactAdmission :: CanonicalInterfaceAdmission
  , retainedArtifactDependencies :: [ExactIfaceArtifact]
  }

retainedCompilerArtifactClosure
  :: ExactScope -> [ExactIfaceArtifact] -> [(String, String)]
  -> Either FinalizedExecutionFailure [RetainedCompilerArtifact]
retainedCompilerArtifactClosure scope interfaces roots = do
  _ <- foldM uniqueOwner Set.empty interfaces
  (_, modules) <- foldM (visit Set.empty) (Set.empty, []) roots
  pure (reverse modules)
  where
    admissions = scopeSourceOriginalInterfaces scope
    admittedArtifacts = Map.fromList [((exactUnit artifact, exactModule artifact), artifact)
      | (artifact,_,_) <- scopeInterfaces scope]
    uniqueOwner owners artifact =
      let key = (exactUnit artifact,exactModule artifact)
      in if key `Set.member` owners then Left (FinalizedExecutionDuplicateOwner key)
         else Right (Set.insert key owners)
    artifacts = Map.fromList [((exactUnit artifact, exactModule artifact), artifact)
      | artifact <- interfaces]
    visit active state@(completed, _) key
      | isReservedSessionModuleName (snd key) = Left (FinalizedExecutionOwnerMissing key)
      | key `Set.member` active = Left (FinalizedExecutionCycle key)
      | key `Set.member` completed = Right state
      | otherwise = do
          admission <- maybe (Left (FinalizedExecutionOwnerMissing key)) Right (Map.lookup key admissions)
          artifact <- maybe (Left (FinalizedExecutionOwnerMissing key)) Right (Map.lookup key artifacts)
          admitted <- maybe (Left (FinalizedExecutionOwnerMissing key)) Right (Map.lookup key admittedArtifacts)
          unless (exactSha256 artifact == exactSha256 admitted) $
            Left (FinalizedExecutionInterfaceMismatch key)
          let requirements = Map.toAscList (admittedInterfaceRequirements admission)
          dependencyArtifacts <- forM requirements $ \(required, seal) -> case Map.lookup required artifacts of
            Just dependency | exactSha256 dependency == seal -> Right dependency
            _ -> Left (FinalizedExecutionDependencyMismatch key required)
          (closed, dependencies) <- foldM (visit (Set.insert key active)) state (map fst requirements)
          let selected = RetainedCompilerArtifact artifact admission dependencyArtifacts
          pure (Set.insert key closed, selected : dependencies)

-- Close only compiler execution demand. Every edge is an already admitted
-- canonical interface seal; no native reachability, source path or candidate
-- ordering can manufacture a missing compiler owner.
retainedCompilerClosure
  :: FilePath -> HscEnv -> ExactScope -> [(ExactIfaceArtifact, ModIface)]
  -> [(String, String)] -> Either FinalizedExecutionFailure [RetainedCompilerModule]
retainedCompilerClosure directory env scope interfaces roots = do
  selected <- retainedCompilerArtifactClosure scope (map fst interfaces) roots
  pure [stage index artifact | (index, artifact) <- zip [0 :: Int ..] selected]
  where
    stage index selected =
      let artifact = retainedCompilerInterface selected
          summary = exactInterfaceSummary env artifact
          prefix = directory </> ("retained-" ++ show index)
          location = (ms_location summary)
            { ml_hi_file = prefix ++ ".hi", ml_dyn_hi_file = prefix ++ ".dyn_hi"
            , ml_obj_file = prefix ++ ".o", ml_dyn_obj_file = prefix ++ ".dyn_o"
            , ml_hie_file = prefix ++ ".hie" }
          dependencyKeys = [mkNodeKey (ModuleNode [] (exactInterfaceSummary env dependency))
            | dependency <- retainedArtifactDependencies selected]
      in RetainedCompilerModule artifact (retainedArtifactAdmission selected)
          (summary {ms_location = location}) dependencyKeys


-- Linker hooks and diagnostic collectors belong to one cycle. Restore both
-- even when refusal or cancellation prevents the final environment handoff.
withCycleHooks :: Ghc a -> Ghc a
withCycleHooks action = reifyGhc $ \session -> bracket
  (reflectGhc ((\env -> (hsc_hooks env, hsc_logger env)) <$> getSession) session)
  (\(hooks, logger) -> reflectGhc
    (getSession >>= \env -> setSession env {hsc_hooks=hooks, hsc_logger=logger}) session)
  (const (reflectGhc action session))

-- GHC offsets native -I paths and raw -include operands itself. Raw -optP
-- include directories otherwise reach CPP relative to the daemon. Adjust
-- only the invocation copy, leaving retained flags and fingerprints alone.
cppInvocation :: HscEnv -> HscEnv
cppInvocation env
  | Nothing <- workingDirectory flags = env
  | otherwise = env {hsc_dflags = flags {toolSettings = invocation}}
  where
    flags = hsc_dflags env
    -- GHC stores options in reverse. Pair operands in command-line order.
    argv = getOpts flags (toolSettings_opt_P . toolSettings)
    invocation = (toolSettings flags) {toolSettings_opt_P = reverse (offset argv)}
    offset ("-include":file:rest) = "-include" : file : offset rest
    offset ("-I":dir:rest) = "-I" : root dir : offset rest
    offset (('-':'I':dir):rest) | not (null dir) && dir /= "-" =
      ("-I" ++ root dir) : offset rest
    offset (arg:rest) = arg : offset rest
    offset [] = []
    root dir | "=" `isPrefixOf` dir || "$SYSROOT" `isPrefixOf` dir = dir
             | otherwise = augmentByWorkingDirectory flags dir

-- GHC's summary walk reaches this phase hook for every actually demanded
-- source. FileArgs parses the module's real LANGUAGE/OPTIONS before either
-- preprocessing phase can run; a frontend-only check would be too late.
withSourcePreprocessing :: Bool -> FilePath -> Maybe (IORef [(String,Diag)]) -> Ghc a -> Ghc a
withSourcePreprocessing enabled path warnings action
  | not enabled && isNothing warnings = action
  | otherwise = reifyGhc $ \session -> do
      targetInputs <- newIORef (Set.singleton path)
      targetWarnings <- newIORef []
      result <- bracket
        (reflectGhc (install targetInputs targetWarnings) session)
        (\original -> reflectGhc (do
          current <- getSession
          setSession current {hsc_hooks=(hsc_hooks current) {runPhaseHook=original}}) session)
        (const (reflectGhc action session))
      -- GHC emits only the final FileArgs warnings after preprocessing. Keep
      -- that actual result, without replaying its printing or fatal-warning
      -- decision. A failed downsweep retains its original exception transport.
      forM_ warnings $ \reference -> do
        diagnostics <- readIORef targetWarnings
        atomicModifyIORef' reference (\known ->
          ([(renderDiag diagnostic,diagnostic) | diagnostic <- diagnostics] ++ known,()))
      pure result
  where
    install targetInputs targetWarnings = do
      env <- getSession
      when enabled $ liftIO (observeWorldHeaderFailure WorldPreprocessingEntry path (hsc_dflags env) (hsc_dflags env)
        (requireWorldModuleHeaderFlags path (hsc_dflags env)))
      let admitted = hsc_dflags env
          original = runPhaseHook (hsc_hooks env)
          delegate :: forall value. TPhase value -> IO value
          delegate phase = case original of
            Nothing -> runPhase phase
            Just (PhaseHook operation) -> operation phase
          guarded :: forall value. TPhase value -> IO value
          guarded phase = case phase of
            T_Unlit _ _ source | enabled -> throwIO (WorldModulePolicyFailure source WorldLiterateSource)
            T_Cpp _ _ source | enabled -> throwIO (WorldModulePolicyFailure source WorldPreprocessing)
            T_HsPp _ _ source _ | enabled -> throwIO (WorldModulePolicyFailure source WorldPreprocessing)
            T_Unlit _ _ source -> observeOutput source (delegate phase)
            T_Cpp pipe sourceEnv source ->
              observeOutput source (delegate (T_Cpp pipe (cppInvocation sourceEnv) source))
            T_HsPp _ _ _ source -> observeOutput source (delegate phase)
            T_FileArgs sourceEnv source -> do
              when enabled (requireWorldHeaderPolicy WorldBeforeFileArguments source admitted (hsc_dflags sourceEnv))
              result@(effective,parserWarnings,flagWarnings) <- delegate phase
              when enabled (requireWorldHeaderPolicy WorldAfterFileArguments source admitted effective)
              selected <- Set.member source <$> readIORef targetInputs
              let messages = unionMessages (GhcPsMessage <$> parserWarnings) (GhcDriverMessage <$> flagWarnings)
                  visible = mkMessages (listToBag [message | message <- toList (getMessages messages)
                    , errMsgSeverity message == SevWarning])
              when selected $ writeIORef targetWarnings (diagsFromMessages visible)
              pure result
            _ -> delegate phase
          observeOutput :: FilePath -> IO FilePath -> IO FilePath
          observeOutput source operation = do
            output <- operation
            selected <- Set.member source <$> readIORef targetInputs
            when selected (modifyIORef' targetInputs (Set.insert output))
            pure output
      -- Existing load admission already refuses arbitrary custom phase hooks.
      -- Refuse them before preprocessing too, rather than execute an opaque
      -- callback and only later discover that its effects were unsupported.
      when (enabled && isJust original) (liftIO (throwIO CustomLoadPhaseHook))
      setSession env {hsc_hooks=(hsc_hooks env) {runPhaseHook=Just (PhaseHook guarded)}}
      pure original

-- QuasiQuotes enables syntax; only a parsed occurrence can run its provider.
-- Header admission still precedes preprocessing and refuses every option that
-- can execute before the immutable parser proof is available.
requireWorldModuleHeaderFlags :: FilePath -> DynFlags -> IO ()
requireWorldModuleHeaderFlags path flags = do
  when (hasUnconditionallyUntrackedCompileTimeExecution flags)
    (throwIO (WorldModulePolicyFailure path WorldUntrackedOptions))
  -- GHC also records bytecode generation independently of the current backend.
  -- Keep every demanded source in the checking policy before make can invoke
  -- a compiler or read uncaptured foreign headers.
  when (backendGeneratesCode (backend flags)
      || any (`gopt` flags) [Opt_ByteCode,Opt_ByteCodeAndObjectCode])
    (throwIO (WorldModulePolicyFailure path WorldCodeGeneration))
  when (any (`gopt` flags) [Opt_WriteHie,Opt_DumpToFile,Opt_Hpc])
    (throwIO (WorldModulePolicyFailure path WorldSideOutputs))

-- Demand renaming can load interfaces before make starts. Both stages use
-- the same admitted header policy before any interface or external input use.
data WorldHeaderPhase
  = WorldAuthoredHeader | WorldPreprocessingEntry | WorldBeforeFileArguments
  | WorldAfterFileArguments | WorldDownsweepGraph | WorldCanonicalGraph
  deriving (Show)

requireWorldHeaderPolicy :: WorldHeaderPhase -> FilePath -> DynFlags -> DynFlags -> IO ()
requireWorldHeaderPolicy phase path admitted effective = observeWorldHeaderFailure phase path admitted effective $ do
  requireWorldModuleHeaderFlags path effective
  requireWorldOutputPolicy path admitted effective
  unless (importPaths effective == importPaths admitted
      && workingDirectory effective == workingDirectory admitted
      && packageInterfaceWays effective == packageInterfaceWays admitted
      && not (packageFlagsChanged admitted effective))
    (throwIO (WorldModulePolicyFailure path WorldSearchInputsChanged))

observeWorldHeaderFailure :: WorldHeaderPhase -> FilePath -> DynFlags -> DynFlags -> IO value -> IO value
observeWorldHeaderFailure phase path admitted effective action = action `catch` \(failure :: WorldModulePolicyFailure) -> do
  emitWorldAcquisitionRejection "world header policy" path
    ("phase=" ++ show phase ++ " admitted=" ++ properties admitted
      ++ " effective=" ++ properties effective ++ " refusal=" ++ show failure)
  throwIO failure
  where
    properties flags = show
      [ ("generates-code",backendGeneratesCode (backend flags))
      , ("writes-files",backendWritesFiles (backend flags))
      , ("bytecode",gopt Opt_ByteCode flags)
      , ("bytecode-and-object",gopt Opt_ByteCodeAndObjectCode flags)
      , ("quasiquotes",xopt LangExt.QuasiQuotes flags)
      , ("template-haskell",xopt LangExt.TemplateHaskell flags)
      , ("static-pointers",xopt LangExt.StaticPointers flags)
      , ("external-preprocessor",gopt Opt_Pp flags) ]

-- Compare with the operation's fixed admitted policy, not a source environment
-- that may already contain another module's options. GHC sets dumpPrefix from
-- each filename itself; only the explicit override belongs to source policy.
requireWorldOutputPolicy :: FilePath -> DynFlags -> DynFlags -> IO ()
requireWorldOutputPolicy path admitted effective =
  unless (policy effective == policy admitted)
    (throwIO (WorldModulePolicyFailure path WorldOutputPolicyChanged))
  where
    policy flags =
      ( (hiDir flags,objectDir flags,hieDir flags,stubDir flags,dumpDir flags,hpcDir flags,temp flags)
      , (outputFile_ flags,dynOutputFile_ flags,outputHi flags,dynOutputHi flags,dumpPrefixForce flags)
      , (hiSuf_ flags,hieSuf flags,objectSuf_ flags,dynHiSuf_ flags,dynObjectSuf_ flags,hcSuf flags)
      , ghcLink flags
      , map (`gopt` flags)
          [Opt_WriteInterface,Opt_WriteIfSimplifiedCore,Opt_WriteHie,Opt_DumpToFile,Opt_Hpc
          ,Opt_KeepTmpFiles,Opt_KeepHscppFiles,Opt_KeepHcFiles,Opt_KeepSFiles,Opt_KeepLlvmFiles
          ,Opt_KeepHiFiles,Opt_KeepOFiles,Opt_BuildDynamicToo])
    temp flags = case tmpDir flags of TempDir directory -> directory

-- Make owns temporary interface cleanup. Every candidate view is staged in
-- this private request directory, retained through deferred target checking,
-- then removed on success, refusal or cancellation.
withCompilerViewDirectory :: (CycleInterfaceViews -> Ghc a) -> Ghc a
withCompilerViewDirectory = withCompilerInterfaceViews

-- A denied original selection is an input refusal, distinct from authored
-- GHC errors and from optional compile-time execution failures.
withSourceSelectionRefusal :: Ghc a -> Ghc a
withSourceSelectionRefusal action = reifyGhc $ \session ->
  reflectGhc action session `catch` refuseOriginal `catch` refuseInput
  where
    refuseOriginal :: ExecutionSourceFailure -> IO a
    refuseOriginal = throwIO . OriginalSourceSelectionRejected
    refuseInput :: IOException -> IO a
    refuseInput = throwIO . OriginalSourceSelectionInputUnavailable . show

-- Explicit authored imports demand current canonical source proof even for a
-- captured lexical owner. An issued published root and its selected original
-- dependencies retain the same completed products;
-- reload inspection separately demands current proof for the entire original scope.
-- Available retained requirements alone never create a source demand.
selectCurrentSourceOriginals
  :: ExactScope -> MatchedImportDriver -> Maybe GeneratedScaffoldRecipe -> ModuleGraph
  -> Ghc (Maybe SourceSelectedOriginals)
selectCurrentSourceOriginals admitted resolved recipe sourceGraph = do
  let intents = matchedImportIntents resolved
  initial <- getSession
  let home = homeUnitId (hsc_home_unit initial)
      exactOwners = Map.fromList [((exactUnit artifact,exactModule artifact),artifact)
        | (artifact,_,_) <- scopeInterfaces admitted]
      lexicalOwners = Set.fromList (map fst (scopeLexical admitted))
      reloadInspection = case scopePurpose admitted of
        ExactReloadInspectionPurpose{} -> True
        _ -> False
      publishedOwners = if reloadInspection then Set.empty else
        (scopeCompletedSourceOriginals admitted `Set.intersection` lexicalOwners)
          `Set.difference` scopeSourceSelectedOwners admitted
      checkedOwners = Set.fromList [(exactUnit artifact,exactModule artifact)
        | artifact <- scopeValueInterfaces admitted]
      sourceSummaries = [summary | ModuleNode _ summary <- mgModSummaries' sourceGraph]
      localOwner (qualifier,name) = case qualifier of
        NoPkgQual -> Just (unitString home,moduleNameString (unLoc name))
        ThisPkg unit | unit == home -> Just (unitString unit,moduleNameString (unLoc name))
        _ -> Nothing
      reloadOwners = if reloadInspection then Map.keysSet (scopeSourceOriginalInterfaces admitted)
        `Set.intersection` lexicalOwners else Set.empty
      requestedOwners = reloadOwners `Set.union` Set.fromList
        [key | AuthoredSourceImport owner qualifier <- intents
        , Just key <- [localOwner (renameRawPkgQual (hsc_unit_env initial) owner qualifier, noLoc owner)]
        , key `Set.notMember` publishedOwners]
      freshImports = Map.fromList
        [((unitString (moduleUnit (ms_mod summary)),moduleNameString (ms_mod_name summary)),
          Set.fromList [key | imported <- ms_textual_imps summary ++ ms_srcimps summary
            , Just key <- [localOwner imported]])
        | summary <- sourceSummaries]
      -- A fresh authored provider's imports are current source demands too.
      -- Only its actual GHC downsweep edges propagate demand; retained lexical
      -- edges and generated target imports never seed this closure.
      sourceDemands selected =
        let grown = Set.unions (selected :
              [imports | key <- Set.toList selected, sourceProvider key
                , Just imports <- [Map.lookup key freshImports]])
         in if grown == selected then selected else sourceDemands grown
      authoredOwners = Set.filter currentProvider (sourceDemands requestedOwners)
      sourceProvider key = case Map.lookup key (scopeInterfaceEvidence admitted) of
        Nothing -> True -- A fresh provider can introduce an already retained dependency.
        Just (ModuleInterfaceEvidence proof) -> isSourceOriginal (canonicalOrigin proof)
        _ -> False
      currentProvider key = Map.member key exactOwners && sourceProvider key
      hiddenImports = [(summary,imported,key) | summary <- sourceSummaries
        , imported <- ms_textual_imps summary ++ ms_srcimps summary
        , Just key <- [localOwner imported], Map.member key exactOwners
        , (key `Set.notMember` lexicalOwners || key `Set.member` scopeSourceSelectedOwners admitted
          || key `Set.member` authoredOwners)
        , key `Set.notMember` checkedOwners]
  if null hiddenImports && Set.null reloadOwners then pure Nothing else do
    closure' <- liftIO (readScopedInterfaceClosure initial admitted
      (Map.elems exactOwners) (scopeValueInterfaces admitted))
      >>= either (liftIO . fail) pure
    selected <- either (liftIO . throwIO) pure
      (selectCapturedInterfaceInputs closure' (Map.elems exactOwners))
    hydrated <- hydratedExactEnvironment <$> liftIO (hydrateInterfaceInputs initial selected)
    scaffold <- case recipe of
      Nothing -> pure noGeneratedScaffoldImports
      Just protected -> do
        (whole,driver) <- either (liftIO . fail) pure (generatedImportDriver resolved)
        liftIO (readGeneratedScaffoldImportAuthority closure'
          protected whole driver sourceGraph hydrated)
          >>= either (liftIO . fail) pure
    let roots = Set.toAscList (reloadOwners `Set.union` Set.fromList [key | (summary,imported,key) <- hiddenImports
          , key `Set.notMember` publishedOwners
          , key `Set.member` authoredOwners || not (permitsGeneratedScaffoldImport scaffold summary key imported)])
    case roots of
      [] -> pure Nothing
      root : _ -> do
        includes <- maybe (liftIO (throwIO (ExecutionSourceUnavailable root))) pure
          (scopeIncludePaths admitted)
        -- The Finder uses this request's session roots. Unchanged summaries
        -- can retain flags from an earlier request; those historical roots
        -- neither extend nor replace the current sealed search order.
        unless (importPaths (hsc_dflags initial) == includes) $
          liftIO (throwIO (ExecutionSourceSearchChanged root (importPaths (hsc_dflags initial))))
        (validation,selectedKeys) <- validateCurrentCanonicalSources admitted (matchedImportDriver resolved) sourceGraph roots
        let selectedGraph = mkModuleGraph [node | node@(ModuleNode _ summary) <-
              mgModSummaries' (validatedOriginalGraph validation)
              , (unitString (moduleUnit (ms_mod summary)),moduleNameString (ms_mod_name summary)) `Set.member` selectedKeys]
            current = validatedOriginalEvidence validation
            selectedModules = [node | node <- dependencyModules current
              , (dependencyModuleUnit node,dependencyModuleName node) `Set.member` selectedKeys]
            relevantImports = Set.fromList
              [(dependencyImportQualifier edge,dependencyImportName edge,dependencyImportBoot edge)
              | node <- selectedModules, edge <- dependencyModuleImports node]
              `Set.union` Set.fromList
                [(dependencyQualifier qualifier,moduleNameString (unLoc name),False)
                | (summary,imported@(qualifier,name),key) <- hiddenImports
                , key `Set.member` selectedKeys
                , key `Set.member` authoredOwners || not (permitsGeneratedScaffoldImport scaffold summary key imported)]
            relevant resolution = (dependencyResolutionQualifier resolution,dependencyResolutionModule resolution,
              dependencyResolutionBoot resolution) `Set.member`
                (relevantImports `Set.difference` validatedOriginalExactImports validation)
        (sources,complete) <- liftIO (captureDependencySources DiskInputs selectedGraph)
        unless complete $ liftIO (throwIO (ExecutionSourceChangedDuring root CurrentSourceSelectionIncomplete))
        let resolutions = filter relevant (dependencyResolutions current)
        absent <- liftIO (revalidateDependencyResolutions resolutions)
        unless absent $ liftIO (throwIO (ExecutionSourceResolutionChanged root))
        let evidence = current
              { dependencyCacheSafe=True, dependencySelectionComplete=True
              , dependencySources=sources, dependencyModules=selectedModules
              , dependencyResolutions=resolutions
              , dependencyPackages=Set.toAscList (Set.fromList
                  [dependencyImportName edge | node <- selectedModules, edge <- dependencyModuleImports node
                  , isNothing (dependencyImportSelected edge)
                  , (dependencyImportQualifier edge,dependencyImportName edge,dependencyImportBoot edge)
                      `Set.notMember` validatedOriginalExactImports validation]) }
            selected = SourceSelectedOriginals
              [(key,canonicalCertificateSha256 proof,exactSha256 (exactOwners Map.! key),canonicalSourceSha256 proof)
              | key <- Set.toAscList selectedKeys, let proof = scopeModuleInterfaceProofs admitted Map.! key] evidence
        setSession initial
        pure (Just selected)

-- Actual GHC downsweep names demand Context-selected canonical source rows.
-- Type requirements walk only their exact acquired associations. Source files
-- are resolved from the held world's closed roots and checked by the same
-- canonical validator as the ordinary exact-scope route.
withHeldWorldSourceRefusal :: Ghc value -> Ghc value
withHeldWorldSourceRefusal action = reifyGhc $ \session ->
  reflectGhc action session `catch` refuseSource `catch` refuseInput
  where
    refuseSource :: ExecutionSourceFailure -> IO value
    refuseSource failure = do
      emitWorldAcquisitionRejection "world source import" "<held captured source>" (show failure)
      throwIO $ case failure of
        ExecutionSourceUnsupported _ -> WorldCellUnsupported
        _ -> WorldCellUnavailable
    refuseInput :: IOException -> IO value
    refuseInput failure = do
      emitWorldAcquisitionRejection "world source import" "<held captured source>" (show failure)
      throwIO WorldCellUnavailable

-- A single qualification owns a closed canonical graph and the actual HMI
-- knots that passed checkOldIface. The completed driver can add incoming edges
-- to those roots. It cannot change the selected TYPE closure, any canonical
-- module's own edges, or the search witnesses behind those edges.
matchedWorldQualification :: SourceValidationInputs -> WorldImportBasis
  -> SourceGraphObservation -> Maybe (ValidatedOriginalSources,[DependencySource])
matchedWorldQualification (SourceValidationInputs (WorldSourceValidation _ _) captured proofs _) basis
    (SourceGraphObservation graph observed _) = do
  [batch] <- pure (worldImportValidatedSources basis)
  let selected = Map.keysSet proofs
      issued = validatedOriginalEvidence batch
      key summary = (unitString (moduleUnit (ms_mod summary)),moduleNameString (ms_mod_name summary))
      regular = [summary | ModuleNode _ summary <- mgModSummaries' (validatedOriginalGraph batch)]
      actual = Map.fromList [(key summary,summary) | ModuleNode _ summary <- mgModSummaries' graph
        , ms_hsc_src summary == HsSrcFile]
      sameSummary previous = case Map.lookup (key previous) actual of
        Just current ->
          ms_hsc_src previous == HsSrcFile && ms_mod previous == ms_mod current
          && ml_hs_file (ms_location previous) == ml_hs_file (ms_location current)
          && ms_hs_hash previous == ms_hs_hash current
          && sameImportSourcePolicy (ms_hspp_opts previous) (ms_hspp_opts current)
          && not (xopt LangExt.Cpp (ms_hspp_opts previous))
        Nothing -> False
      selectedNodes evidence = Map.fromList
        [(owner,node) | node <- dependencyModules evidence
        , let owner = (dependencyModuleUnit node,dependencyModuleName node)
        , owner `Set.member` selected, not (dependencyModuleBoot node)]
      resolutionKey row = (dependencyResolutionQualifier row,dependencyResolutionModule row,dependencyResolutionBoot row)
      resolutions = Map.fromList [(resolutionKey row,row) | row <- dependencyResolutions observed]
      -- The completed observation checked both hashes in a single read. Its
      -- rows are ordered by logical path, which can differ from the path used
      -- to authenticate the canonical bytes. Keep only those exact pairs.
      expected = Map.fromList [(validatedSourceLogicalPath row,dependencySourceSha256 (validatedSourceProof row))
        | row <- Map.elems (validatedOriginalSourceModules batch)]
      sources = filter ((`Map.member` expected) . dependencySourcePath) (dependencySources observed)
  guard (Map.keysSet (validatedOriginalSourceModules batch) == selected
    && length sources == Set.size selected
    && [(dependencySourcePath row,dependencySourceSha256 row) | row <- sources] == Map.toAscList expected
    && validatedOriginalArtifacts batch == map (fst . verifiedExactInterface) (verifiedInterfaceProducts captured)
    && length regular == Set.size selected && Set.fromList (map key regular) == selected
    && all sameSummary regular && selectedNodes issued == selectedNodes observed
    && all (\row -> Map.lookup (resolutionKey row) resolutions == Just row) (dependencyResolutions issued))
  -- Preserve the original canonical module order. Only the completed driver
  -- can witness a direct import of a root with no canonical importer.
  pure (batch {validatedOriginalEvidence=issued {dependencyResolutions=dependencyResolutions observed}},sources)
matchedWorldQualification _ _ _ = Nothing

verifyWorldSelection :: WS.WorldSources -> SourceSelectedOriginals -> IO WorldSourceBasis
verifyWorldSelection sources selected@(SourceSelectedOriginals _ evidence) =
  case WS.verifySources sources (dependencySources evidence) >>
       WS.verifyResolutions sources (dependencyResolutions evidence) of
    Left _ -> throwIO WorldCellUnavailable
    Right () -> pure (WorldSourceBasis sources (Just selected))

captureHeldWorldSourceSelection :: WorldSourceHeaders -> Bool -> WorldInputFacts -> IORef HydratedInterfaceClosure
  -> WorldImportBasis -> WorldPrefixLexicalOwners -> ParsedModule -> SourceGraphObservation
  -> Ghc WorldSourceSelection
captureHeldWorldSourceSelection headers reuse facts accumulated imported (WorldPrefixLexicalOwners prefixOwners) driverRoot
    observation@(SourceGraphObservation graph _ _) = do
  environment <- getSession
  let ownerKey owner = (unitString (moduleUnit owner),moduleNameString (moduleName owner))
      home = unitString (homeUnitId (hsc_home_unit environment))
      -- This classifies actual lexical edges; TYPE dependencies do not
      -- themselves become imports or current-source claims.
      importedOwners = Map.fromList
        [(mkModuleName (exactModule artifact),exactUnit artifact)
        | entry <- worldImportEntries imported
        , let artifact = worldTypeEntryArtifact entry
        , exactUnit artifact == home]
      summaries
        | worldInputsPrimaryIsEmpty facts = []
        | otherwise = [summary | ModuleNode _ summary <- mgModSummaries' graph]
      demanded = Set.fromList [ownerKey (ms_mod summary) | summary <- summaries
        , worldHasSelectedSource facts (ownerKey (ms_mod summary))]
      unsupported = [ownerKey (ms_mod summary) | summary <- summaries
        , worldHasSelectedPrimary facts (ownerKey (ms_mod summary))
        , not (worldHasSelectedSource facts (ownerKey (ms_mod summary)))]
  unless (null unsupported) $ liftIO $ do
    emitWorldAcquisitionRejection "world source import" "<held Context association>"
      ("selected primary owners lack admitted source associations (first 16): " ++ show (take 16 unsupported))
    throwIO WorldCellUnsupported
  carriedOwners <- liftIO (mergeWorldLexicalOwners [importedOwners,prefixOwners])
  if Set.null demanded then pure (WorldSourceSelection (WorldSourceBasis (worldNamespace headers) Nothing)
      (snd (sourceEvidenceGraphFor carriedOwners carriedOwners graph)) imported Map.empty Nothing) else do
    let typeEntries = worldImportTypeInputs imported
        proofs = Map.mapMaybeWithKey (\key candidate -> case candidate of
          PhysicalWorldImportCandidate _ _ proof (QualifiedWorldSource _) _ | key `Set.member` demanded -> Just proof
          _ -> Nothing) (worldImportCandidates imported)
    unless (demanded `Set.isSubsetOf` Map.keysSet proofs) $ liftIO $ do
      emitWorldAcquisitionRejection "world source import" "<held Context association>"
        "demanded source lacks a validated physical candidate"
      throwIO WorldCellUnsupported
    private <- liftIO (readIORef accumulated)
    inputs <- either (liftIO . throwIO) pure (hydratedClosureAsCapturedInputs private >>= \captured -> worldSourceValidationInputs headers Nothing typeEntries captured proofs)
    -- The selected SOURCE roots bring their entire exact TYPE requirement
    -- closure. The shared validator derives source-less Finder locations and
    -- downsweep exclusions from every noncanonical artifact in that closure.
    -- Checked values are never promoted into a SOURCE module's TYPE closure.
    (validation,selectedKeys,observedSources) <- case guard reuse >> matchedWorldQualification inputs imported observation of
      Nothing -> do
        (checked,keys) <- validateCanonicalSourceInputs inputs (Just driverRoot) graph (Set.toAscList demanded)
        pure (checked,keys,Nothing)
      Just (batch,sources) -> do
        -- Keep the driver's Finder and check its current package selections.
        -- Only boot-qualified package seals can cross phases.
        let packages = Map.fromList [(root,key) | (key,entry) <- Map.toList (Map.restrictKeys typeEntries demanded)
              , root <- packageInterfaces (worldTypeEntryPackages entry)]
        liftIO $ withPackageRootObservationsUsing (worldPackageSource headers) environment $ \observations ->
          forM_ (Map.toAscList packages) $ \(root,key) ->
            validatePackageImportRootWithin observations root >>= either
              (const (throwIO (ExecutionSourcePackageChanged key))) pure
        bound <- liftIO (restoreHydratedInterfaceEnvironment (validatedOriginalInputs batch) environment)
        setSession (hydratedExactEnvironment bound)
        pure (batch {validatedOriginalInputs=bound},demanded,Just sources)
    unless (selectedKeys == Map.keysSet proofs) $ liftIO $
      throwIO (WorldInputsFailure WorldInputsCorrupt
        "World source validation changed its selected physical owners")
    let selectedGraph = mkModuleGraph [node | node@(ModuleNode _ summary) <-
          mgModSummaries' (validatedOriginalGraph validation),ownerKey (ms_mod summary) `Set.member` selectedKeys]
        current = validatedOriginalEvidence validation
        modules = [node | node <- dependencyModules current
          , (dependencyModuleUnit node,dependencyModuleName node) `Set.member` selectedKeys]
    exactOwners <- liftIO $ mergeWorldLexicalOwners (carriedOwners :
      [Map.singleton (mkModuleName name) unit | (unit,name) <- Set.toAscList selectedKeys])
    let (_,allImports) = sourceEvidenceGraphFor exactOwners exactOwners graph
        imports = filter (\((unit,name,_),_) -> Set.notMember (unit,name) selectedKeys) allImports
        relevantImports = Set.fromList [(dependencyImportQualifier edge,dependencyImportName edge,dependencyImportBoot edge)
          | node <- modules,edge <- dependencyModuleImports node]
          `Set.union` Set.fromList [(qualifier,name,boot) | (_,edges) <- imports
            ,(qualifier,name,boot,unit) <- edges, (unit,name) `Set.member` selectedKeys]
        resolutionKey resolution = (dependencyResolutionQualifier resolution,dependencyResolutionModule resolution,
          dependencyResolutionBoot resolution)
        requiredResolutions = relevantImports `Set.difference` validatedOriginalExactImports validation
        resolutions = filter ((`Set.member` requiredResolutions) . resolutionKey) (dependencyResolutions current)
        observedResolutions = Set.fromList (map resolutionKey resolutions)
    unless (observedResolutions == requiredResolutions && length resolutions == Set.size observedResolutions) $ liftIO $ do
      emitWorldAcquisitionRejection "world source import" "<held source selection>"
        ("source resolution projection is incomplete or duplicated; required=" ++ show (Set.size requiredResolutions)
          ++ "; emitted=" ++ show (length resolutions) ++ "; missing(first 16)="
          ++ show (take 16 (Set.toAscList (requiredResolutions `Set.difference` observedResolutions))))
      throwIO (ExecutionSourceIncomplete (ownerKey (ms_mod (pm_mod_summary driverRoot))))
    sources <- case observedSources of
      Just rows -> pure rows
      Nothing -> do
        (rows,complete) <- liftIO (captureDependencySources (HeldInputs (worldNamespace headers) Nothing) selectedGraph)
        unless complete (liftIO (throwIO WorldCellUnavailable))
        pure rows
    selectedPhysical <- forM (Map.toAscList (Map.restrictKeys proofs selectedKeys)) $ \(key,proof) -> do
      entry <- maybe (liftIO (throwIO (WorldInputsFailure WorldInputsCorrupt
        "validated physical source lost its exact TYPE owner"))) pure (Map.lookup key typeEntries)
      pure (key,proof,entry)
    let evidence = current
          {dependencyCacheSafe=True,dependencySelectionComplete=True,dependencySources=sources,dependencyModules=modules
          ,dependencyResolutions=resolutions
          ,dependencyPackages=Set.toAscList (Set.fromList
            [dependencyImportName edge | node <- modules,edge <- dependencyModuleImports node
            ,isNothing (dependencyImportSelected edge)
            ,(dependencyImportQualifier edge,dependencyImportName edge,dependencyImportBoot edge)
              `Set.notMember` validatedOriginalExactImports validation])}
        claims = [(key,canonicalCertificateSha256 proof
          ,exactSha256 (worldTypeEntryArtifact entry)
          ,canonicalSourceSha256 proof)
          | (key,proof,entry) <- selectedPhysical]
        selectedProofs = Map.map ModuleInterfaceAdmission
          (Map.restrictKeys proofs selectedKeys)
    let closure = validatedOriginalInputs validation
        selection = SourceSelectedOriginals claims evidence
    sourceBasis <- liftIO (verifyWorldSelection (worldNamespace headers) selection)
    when (isJust observedSources) $ liftIO $ do
      timing <- readTimingEnabled
      emitCount timing "world.cell.reused_source_qualifications" (toInteger (Set.size demanded))
    liftIO (accumulateHydratedInterfaces accumulated (hydratedExactInputs closure))
    canonical <- liftIO $ captureCanonicalOriginalInputs (hexBytes (worldInputsProducer facts)) closure
      [(proof,worldTypeEntryPackages entry) | (_,proof,entry) <- selectedPhysical]
    pure (WorldSourceSelection sourceBasis imports
      imported selectedProofs (Just canonical))

-- The logical module path and its canonical byte observation are paired at
-- validation; their spellings need not coincide when a source path is aliased.
data ValidatedSourceModule = ValidatedSourceModule
  { validatedSourceLogicalPath :: FilePath
  , validatedSourceProof :: DependencySource
  , validatedSourceImports :: [(DependencyQualifier,String,Bool,Maybe String)]
  }

data ValidatedOriginalSources = ValidatedOriginalSources
  { validatedOriginalGraph :: ModuleGraph
  , validatedOriginalEvidence :: DependencyEvidence
  , validatedOriginalExactImports :: Set.Set (DependencyQualifier,String,Bool)
  , validatedOriginalSourceModules :: Map.Map (String,String) ValidatedSourceModule
  , validatedOriginalInputs :: HydratedExactInterfaces
  , validatedOriginalArtifacts :: [ExactIfaceArtifact]
  , validatedReusableHomes :: !(Maybe HydratedInterfaceClosure)
  }

sourceReuseDisabledForRequest :: IO Bool
sourceReuseDisabledForRequest = (== Just "1") <$> lookupEnv "TIDEPOOL_DISABLE_SOURCE_REUSE"

data SourceValidationPolicy = WorldSourceValidation WorldSourceHeaders (Maybe WorldSiblingQualification)
  | FiniteSourceValidation

data SourcePackageInputs = ExactScopeSourcePackages ExactScope
  | WorldSourcePackages (Map.Map (String,String) PackageImportEvidence)

data SourceValidationInputs = SourceValidationInputs SourceValidationPolicy CapturedInterfaceInputs
  (Map.Map (String,String) CanonicalInterfaceProof) SourcePackageInputs

worldSourceValidationInputs :: WorldSourceHeaders -> Maybe WorldSiblingQualification
  -> Map.Map (String,String) WorldTypeClosureEntry
  -> CapturedInterfaceInputs -> Map.Map (String,String) CanonicalInterfaceProof
  -> Either InterfaceInputFailure SourceValidationInputs
worldSourceValidationInputs headers sibling entries private proofs = do
  primary <- capturedInterfaceInputs (map worldTypeEntryVerifiedInterface (Map.elems entries))
  let keys = Set.fromList [(exactUnit artifact,exactModule artifact)
        | entry <- Map.elems entries,let artifact = worldTypeEntryArtifact entry]
      retainedKeys = [(exactUnit artifact,exactModule artifact)
        | product' <- verifiedInterfaceProducts private,let (artifact,_) = verifiedExactInterface product'
        , (exactUnit artifact,exactModule artifact) `Set.member` keys]
  retained <- selectCapturedInterfaceOwners private retainedKeys
  complete <- mergeCapturedInterfaceInputs [primary,retained]
  pure (SourceValidationInputs (WorldSourceValidation headers sibling) complete proofs
    (WorldSourcePackages (Map.map worldTypeEntryPackages entries)))

sourceValidationPackages :: SourcePackageInputs -> (String,String) -> IO PackageImportEvidence
sourceValidationPackages (WorldSourcePackages packages) key = maybe
  (throwIO (ExecutionSourcePackageChanged key)) pure (Map.lookup key packages)
sourceValidationPackages (ExactScopeSourcePackages scope) key = case
    [(artifact,path,sha) | (artifact,path,sha) <- scopeInterfaces scope
      , (exactUnit artifact,exactModule artifact) == key] of
  [(artifact,path,sha)] -> do
    bytes <- scopeOriginalBytes scope path sha
    either (const (throwIO (ExecutionSourcePackageChanged key))) pure
      (decodeCapturedPackageImports artifact bytes)
  _ -> throwIO (ExecutionSourceIncomplete key)

-- Current source lookup authenticates canonical interfaces, never native
-- products or execution recipes. GHC's exact-interface compatibility check
-- retains usage/type requirements without making them lexical source imports.
validateCurrentCanonicalSources
  :: ExactScope -> ParsedModule -> ModuleGraph -> [(String,String)]
  -> Ghc (ValidatedOriginalSources,Set.Set (String,String))
validateCurrentCanonicalSources admitted driverRoot sourceGraph roots = do
  environment <- getSession
  closure <- liftIO (readScopedInterfaceClosure environment admitted
    [artifact | (artifact,_,_) <- scopeInterfaces admitted] (scopeValueInterfaces admitted))
    >>= either (liftIO . fail) pure
  let inputs = SourceValidationInputs FiniteSourceValidation closure
        (Map.filter (isSourceOriginal . canonicalOrigin) (scopeModuleInterfaceProofs admitted))
        (ExactScopeSourcePackages admitted)
  validateCanonicalSourceInputs inputs (Just driverRoot) sourceGraph roots

-- Both legacy exact-scope and held-world readers supply already authenticated
-- canonical facts/captured package bytes. The current-source compatibility
-- checks below have one owner; this basis grants no native execution rights.
validateCanonicalSourceInputs
  :: SourceValidationInputs -> Maybe ParsedModule -> ModuleGraph -> [(String,String)]
  -> Ghc (ValidatedOriginalSources,Set.Set (String,String))
validateCanonicalSourceInputs inputs driverRoot sourceGraph roots = reifyGhc $ \session -> do
  initial <- reflectGhc getSession session
  reflectGhc (withCompilerInterfaceViews $ \interfaceViews ->
    validateCanonicalSourceInputsWithViews interfaceViews inputs driverRoot sourceGraph roots) session
    `onException` reflectGhc (setSession initial) session

validateCanonicalSourceInputsWithViews
  :: CycleInterfaceViews -> SourceValidationInputs -> Maybe ParsedModule -> ModuleGraph -> [(String,String)]
  -> Ghc (ValidatedOriginalSources,Set.Set (String,String))
validateCanonicalSourceInputsWithViews interfaceViews
    (SourceValidationInputs policy captured proofs packages) driverRoot sourceGraph roots = do
  let (worldOnly,headers,sibling) = case policy of
        WorldSourceValidation offered borrow -> (True,Just offered,borrow)
        FiniteSourceValidation -> (False,Nothing,Nothing)
      interfaces = map verifiedExactInterface (verifiedInterfaceProducts captured)
      inputArtifacts = map fst interfaces
      readPackages = sourceValidationPackages packages
  initial <- getSession
  let ownerKey owner = (unitString (moduleUnit owner),moduleNameString (moduleName owner))
      originals = Map.fromList [((exactUnit artifact,exactModule artifact),iface) | (artifact,iface) <- interfaces]
      excluded = [mkModuleName (exactModule artifact) | artifact <- inputArtifacts
        , Map.notMember (exactUnit artifact,exactModule artifact) proofs]
  let prefix = "world.cell.canonical_headers_"
  currentEnv <- case headers of
    Nothing -> do
      finder <- liftIO initFinderCache
      pure initial {hsc_FC=finder}
    Just inputs -> liftIO (WG.installWorldFinder (worldGraph prefix inputs) initial)
  setSession currentEnv
  resolved <- forM roots $ \key@(_,name) -> do
    unless (Map.member key proofs && not ("Tidepool.Session." `isPrefixOf` name)) $
      liftIO (throwIO (ExecutionSourceIncomplete key))
    found <- liftIO (findImportedModule currentEnv (mkModuleName name) NoPkgQual)
    case found of
      Found location owner | ownerKey owner == key, Just source <- ml_hs_file location -> pure (key,source)
      _ -> liftIO (throwIO (ExecutionSourceUnavailable key))
  swept <- case headers of
    Nothing -> do
      targets <- forM resolved $ \(_,source) -> do
        target <- guessTarget source Nothing Nothing
        pure target {targetAllowObjCode=False}
      setTargets (hsc_targets initial ++ targets)
      depanalSourceModules excluded >>= stabilizeSourceLocations (const False)
    Just inputs -> do
      setTargets []
      -- Resolve every root in the receiver before lending any header. A
      -- sibling must cover precisely these owners and no lexical exclusion.
      let matches graph = sort [(ownerKey (ms_mod summary),ml_hs_file (ms_location summary))
                              | ModuleNode _ summary <- mgModSummaries' graph]
                        == sort [(key,Just path) | (key,path) <- resolved]
      offered <- case (worldSupportAttempt inputs,worldHeaderTable inputs,sibling) of
        _ | wholeGraphDiagnostics (hsc_dflags initial) -> pure Nothing
        (Just (WorldSupportAttempt _ required Nothing _),Just table,Just borrow)
          | let owners = Set.fromList [mkModuleName name | ((_,name),_) <- resolved]
          , eligibleWorldSupport inputs required excluded owners -> liftIO $ do
              rows <- borrow owners
              case rows of
                Just selected | let graph = bindWorldGraph currentEnv selected, matches graph -> do
                  admitted <- WG.adoptWorldHeaders table (hsc_dflags currentEnv)
                    [summary | WorldSupportNode _ summary <- selected]
                  pure (if admitted then Just graph else Nothing)
                _ -> pure Nothing
        _ -> do
          local <- selectedWorldGraph headers excluded
          pure $ do
            (graph,_) <- local
            guard (matches graph)
            pure graph
      case offered of
        Just graph -> do
          timing <- liftIO readTimingEnabled
          liftIO (emitCount timing "world.cell.committed_qualification_reused_modules" (toInteger (length roots)))
          setSession currentEnv {hsc_mod_graph=graph}
          pure graph
        _ -> WG.loadWorldSourceGraph (worldGraph prefix inputs) excluded
          (map (mkModuleName . snd) roots) (mkModuleGraph [])
  let summaries = Map.fromList [(ownerKey (ms_mod summary),summary)
        | ModuleNode _ summary <- mgModSummaries' swept, ms_hsc_src summary == HsSrcFile]
      callerSummaries = Map.fromList [(ownerKey (ms_mod summary),summary)
        | ModuleNode _ summary <- mgModSummaries' sourceGraph,ms_hsc_src summary == HsSrcFile]
  let canonicalPath = if worldOnly then pure else canonicalizePath
  forM_ (Map.toList callerSummaries) $ \(key,old) -> forM_ (Map.lookup key summaries) $ \now -> do
    oldPath <- liftIO (traverse canonicalPath (ml_hs_file (ms_location old)))
    nowPath <- liftIO (traverse canonicalPath (ml_hs_file (ms_location now)))
    unless (ms_mod old == ms_mod now && oldPath == nowPath && ms_hs_hash old == ms_hs_hash now) $
      liftIO (throwIO (ExecutionSourceIncomplete key))
  graph <- if worldOnly then admitWorldQuoteFreeModuleGraph False Nothing driverRoot swept else pure swept
  when worldOnly $ forM_ [summary | ModuleNode _ summary <- mgModSummaries' graph] $ \summary -> liftIO $ do
    requireWorldHeaderPolicy WorldCanonicalGraph (ms_hspp_file summary) (hsc_dflags initial) (ms_hspp_opts summary)
  -- Canonical qualification checks only its own roots. The already-admitted
  -- caller graph still owns incoming source-resolution witnesses, including
  -- a selected root that no canonical dependency imports.
  let evidenceGraph = mkModuleGraph (mgModSummaries' graph ++
        [node | node@(ModuleNode _ summary) <- mgModSummaries' sourceGraph
          , ms_hsc_src summary == HsSrcFile
          , Map.notMember (ownerKey (ms_mod summary)) summaries])
  sourceEnvironment <- getSession
  current <- liftIO (dependencyEvidenceFor (maybe DiskInputs (\h -> HeldInputs (worldNamespace h) Nothing) headers) sourceEnvironment ([],True) evidenceGraph [])
  let modules = Map.fromList [((dependencyModuleUnit node,dependencyModuleName node),node)
        | node <- dependencyModules current, not (dependencyModuleBoot node)]
      selectedClosure selectedOwners =
        let children = [key | owner <- Set.toList selectedOwners, Just node <- [Map.lookup owner modules]
              , edge <- dependencyModuleImports node, dependencyImportSelected edge /= Nothing
              , let key = (fst owner,dependencyImportName edge), Map.member key proofs]
            grown = Set.union selectedOwners (Set.fromList children)
         in if grown == selectedOwners then selectedOwners else selectedClosure grown
      selected = selectedClosure (Set.fromList roots)
      selectedImports = Set.fromList [(unit,moduleNameString (unLoc name))
        | ModuleNode _ summary <- mgModSummaries' graph,ownerKey (ms_mod summary) `Set.member` selected
        , (qualifier,name) <- ms_textual_imps summary ++ ms_srcimps summary
        , let unit = unitString (homeUnitId (hsc_home_unit sourceEnvironment))
        , case qualifier of NoPkgQual -> True; ThisPkg actual -> unitString actual == unit; OtherPkg _ -> False
        , Map.member (unit,moduleNameString (unLoc name)) originals]
  selectedInputs <- either (liftIO . throwIO) pure
    (selectCapturedInterfaceOwners captured (Set.toAscList (selected `Set.union` selectedImports)))
  -- GHC's lazy ModDetails close over the environment in which the knot is
  -- tied. Only a complete, standalone selection can use the graph-free boot
  -- context. Rebind the issued homes to this qualification's private Finder.
  (hydratedInputs,reusableHomes) <- liftIO $ case headers >>= worldSupportAttempt of
    Just (WorldSupportAttempt (CompilerBootContext boot finderFacts) _ _ _)
      | Map.keysSet proofs == selected
      , let selectedNames = Set.map (mkModuleName . snd) selected
      , all (\name -> isNothing (lookupHpt (hsc_HPT sourceEnvironment) name)) selectedNames
      , all (\entry -> let (artifact,_) = verifiedExactInterface entry
                       in (exactUnit artifact,exactModule artifact) `Set.member` selected)
          (verifiedInterfaceProducts selectedInputs) -> do
          closed <- forkExactContextWithPackageFacts finderFacts boot
          tied <- hydrateInterfaceInputs closed selectedInputs
          restored <- restoreHydratedInterfaceEnvironment tied sourceEnvironment
          pure (restored,Just (hydratedExactInputs tied))
    _ -> do
      scoped <- hydrateInterfaceInputs sourceEnvironment selectedInputs
      pure (scoped,Nothing)
  let env = hydratedExactEnvironment hydratedInputs
  setSession env
  -- Fresh downsweep excludes admitted source-less owners. Restore only those
  -- verified exact locations after capturing ordinary source resolution;
  -- their imports still have to match the original canonical adjacency.
  let importedExactNames = Set.fromList
        [moduleNameString (unLoc name) | ModuleNode _ summary <- mgModSummaries' graph
          , ownerKey (ms_mod summary) `Set.member` selected
          , (qualifier,name) <- ms_textual_imps summary ++ ms_srcimps summary
          , case qualifier of NoPkgQual -> True; ThisPkg unit -> unit == homeUnitId (hsc_home_unit env); OtherPkg _ -> False]
      exactLocations = Map.fromList
        [((exactUnit artifact,exactModule artifact),artifact)
        | artifact <- inputArtifacts
        , exactModule artifact `Set.member` importedExactNames
        , Map.notMember (exactUnit artifact,exactModule artifact) proofs
        , exactUnit artifact == unitString (homeUnitId (hsc_home_unit env))]
  let observation = SourceGraphObservation graph current []
  liftIO $ forM_ [summary | ModuleNode _ summary <- mgModSummaries' graph
      , Map.member (ownerKey (ms_mod summary)) proofs] $ \summary -> do
    let key = ownerKey (ms_mod summary)
    proof <- maybe (throwIO (ExecutionSourceIncomplete key)) pure (Map.lookup key proofs)
    expected <- maybe (throwIO (ExecutionSourceIncomplete key)) pure (canonicalSourceImports proof)
    forM_ [(boot,qualifier,name) | (boot,imports) <- [(False,ms_textual_imps summary),(True,ms_srcimps summary)]
        , (qualifier,name) <- imports
        , Map.member (unitString (homeUnitId (hsc_home_unit env)),moduleNameString (unLoc name)) exactLocations] $
      \(boot,qualifier,name) -> unless
        ((dependencyQualifier qualifier,moduleNameString (unLoc name),boot,Just (unitString (homeUnitId (hsc_home_unit env)))) `elem` expected)
        (throwIO (ExecutionSourceResolutionChanged key))
  compatibility <- liftIO (installLexicalInterfaces interfaceViews hydratedInputs
    (SourceCompatibilityInputs observation graph (Map.elems exactLocations)))
    >>= either (liftIO . fail) pure
  let installedEnvironment = installedLexicalEnvironment compatibility
  setSession installedEnvironment
  let nativeEnv = env {hsc_mod_graph=mapMG (\summary -> summary
        {ms_hspp_opts=canonicalizeDFlags (ms_hspp_opts summary)}) graph}
  sourceChecks <- forM (Set.toAscList selected) $ \key -> do
    proof <- maybe (liftIO (throwIO (ExecutionSourceIncomplete key))) pure (Map.lookup key proofs)
    summary <- maybe (liftIO (throwIO (ExecutionSourceIncomplete key))) pure (Map.lookup key summaries)
    node <- maybe (liftIO (throwIO (ExecutionSourceIncomplete key))) pure (Map.lookup key modules)
    source <- liftIO (canonicalPath (dependencyModuleSource node))
    (sourceProof,fingerprint) <- case headers of
      Nothing -> liftIO (sourceEvidenceWithFingerprint source)
      Just inputs -> case WS.lookupSource (worldNamespace inputs) source of
        Nothing -> liftIO (throwIO (ExecutionSourceUnavailable key))
        Just file -> pure (WS.sourceEvidence file,WS.sourceFingerprint file)
    unless (dependencySourceSha256 sourceProof == canonicalSourceSha256 proof && fingerprint == ms_hs_hash summary) $
      liftIO (throwIO (ExecutionSourceChangedDuring key
        (OriginalSourceBytesChanged source (canonicalSourceSha256 proof) (dependencySourceSha256 sourceProof))))
    quotes <- if xopt LangExt.QuasiQuotes (ms_hspp_opts summary)
      then quasiQuoteOccurrences (ms_hspp_opts summary) . pm_parsed_source
        <$> parseModuleWithImportRoot (if worldOnly then pure else canonicalizePath) driverRoot summary
      else pure []
    unless (not (hasUnconditionallyUntrackedCompileTimeExecution (ms_hspp_opts summary))
        && not (gopt Opt_Pp (ms_hspp_opts summary)) && not (xopt LangExt.StaticPointers (ms_hspp_opts summary))
        && null quotes && not (any dependencyImportBoot (dependencyModuleImports node))) $
      liftIO (throwIO (ExecutionSourceUnsupported key))
    originalImports <- maybe (liftIO (throwIO (ExecutionSourceIncomplete key))) pure (canonicalSourceImports proof)
    packageProof <- liftIO (readPackages key)
    pure (key,summary,dependencyModuleSource node,sourceProof,originalImports,packageProof)
  -- Share physical package reads only while resolving these imports. Each
  -- occurrence checks its own selected owner and its importer's proof. Close
  -- the observation before checkOldIface can load another interface.
  qualifiedImports <- liftIO $ withPackageRootObservationsUsing
    (maybe observationPackageSource worldPackageSource headers) env $ \observations ->
    forM sourceChecks $ \(key,summary,logical,sourceProof,originalImports,packageProof) -> do
      resolved <- forM [(boot,edge) | (boot,edges) <-
          [(False,ms_textual_imps summary),(True,ms_srcimps summary)], edge <- edges] $ \(boot,(qualifier,name)) -> do
        found <- findImportedModule env (unLoc name) qualifier
        (home,package) <- case found of
          Found _ owner | isHomeUnit (hsc_home_unit env) (moduleUnit owner) ->
            pure (Just (unitString (moduleUnit owner)),Nothing)
          Found _ owner -> pure (Nothing,Just owner)
          _ -> throwIO (ExecutionSourceResolutionChanged key)
        pure ((dependencyQualifier qualifier,moduleNameString (unLoc name),boot,home),package)
      let currentImports = Set.toAscList (Set.fromList (map fst resolved))
      unless (currentImports == originalImports) (throwIO (ExecutionSourceResolutionChanged key))
      forM_ [owner | ((_,_,False,_),Just owner) <- resolved] $ \owner ->
        if owner == gHC_PRIM
          then unless (CompilerPrimitive `elem` compilerProvided packageProof)
            (throwIO (ExecutionSourcePackageChanged key))
          else do
            package <- packageImportRootWithin observations owner >>= either
              (const (throwIO (ExecutionSourcePackageChanged key))) pure
            unless (package `elem` packageInterfaces packageProof)
              (throwIO (ExecutionSourcePackageChanged key))
      pure (key,ValidatedSourceModule logical sourceProof currentImports,Set.fromList [(qualifier,name,boot)
        | (qualifier,name,boot,Just unit) <- currentImports
        , Map.member (unit,name) exactLocations])
  forM_ sourceChecks $ \(key,summary,_,_,_,_) -> do
    iface <- maybe (liftIO (throwIO (ExecutionSourceIncomplete key))) pure (Map.lookup key originals)
    let canonical = summary {ms_hspp_opts=canonicalizeDFlags (ms_hspp_opts summary)}
    decision <- liftIO (checkOldIface (scopeRetainedSummaryHscEnv canonical nativeEnv) canonical (Just iface))
    case decision of
      UpToDateItem _ -> pure ()
      OutOfDateItem reason _ -> liftIO (throwIO (ExecutionSourceChangedDuring key
        (OriginalInterfaceRecompileRequired (ExecutionSourceInterfaceReason reason))))
  let exactImports = Set.unions [imports | (_,_,imports) <- qualifiedImports]
      sourceImports = Map.fromList [(key,imports) | (key,imports,_) <- qualifiedImports]
  -- Qualification's Finder contains cycle-owned files. Publish only the
  -- selected captured/HPT association and caller Finder, never dead views.
  let clean = env {hsc_FC=hsc_FC initial,hsc_targets=hsc_targets initial,hsc_mod_graph=hsc_mod_graph initial}
  closedInputs <- liftIO (restoreHydratedInterfaceEnvironment hydratedInputs clean)
  setSession (hydratedExactEnvironment closedInputs)
  pure (ValidatedOriginalSources graph current exactImports sourceImports closedInputs inputArtifacts reusableHomes,selected)


planExactExecutionLoad
  :: FilePath -> ExactScope -> [(ExactIfaceArtifact, ModIface)] -> [(ExactIfaceArtifact, ModIface)] -> ModuleName
  -> ParsedModule -> ModuleGraph -> ModuleGraph -> Ghc ExactExecutionPlan
planExactExecutionLoad directory admitted interfaces checkedInterfaces targetName driverRoot sourceGraph ordinaryLoad = do
  initial <- getSession
  parsed <- forM [summary | ModuleNode _ summary <- mgModSummaries' sourceGraph
    , xopt LangExt.QuasiQuotes (ms_hspp_opts summary)] $ \summary ->
      parseModuleWithImportRoot canonicalizePath (Just driverRoot) summary
  let quoted = [(parsedModule, occurrences)
        | parsedModule <- parsed
        , let occurrences = quasiQuoteOccurrences (ms_hspp_opts (pm_mod_summary parsedModule)) (pm_parsed_source parsedModule)
        , not (null occurrences)]
      home = homeUnitId (hsc_home_unit initial)
      ownerKey owner = (unitString (moduleUnit owner), moduleNameString (moduleName owner))
      originalByOwner = Map.fromList [((exactUnit artifact,exactModule artifact),iface)
        | (artifact,iface) <- interfaces]
      demandByOwner = Map.union originalByOwner (Map.fromList
        [((exactUnit artifact,exactModule artifact),iface) | (artifact,iface) <- checkedInterfaces])
      localImport (qualifier, name) = case qualifier of
        NoPkgQual -> Just (unitString home,moduleNameString (unLoc name))
        ThisPkg unit | unit == home -> Just (unitString unit,moduleNameString (unLoc name))
        _ -> Nothing
      candidates imports rdr = case rdr of
        Qual qualifier occurrence -> (occurrence,
          [decl | L _ decl <- imports
            , fromMaybe (unLoc (ideclName decl)) (fmap unLoc (ideclAs decl)) == qualifier])
        Unqual occurrence -> (occurrence,
          [decl | L _ decl <- imports
            , ideclQualified decl == NotQualified])
        _ -> (rdrNameOcc rdr,[])
      defining parsedModule rdr =
        let summary = pm_mod_summary parsedModule
            (occurrence,declarations) = candidates (hsmodImports (unLoc (pm_parsed_source parsedModule))) rdr
        in fmap concat $ forM [(importedKey,decl,iface) | imported <- ms_textual_imps summary
            , decl <- declarations
            , getLoc (snd imported) == getLocA (ideclName decl)
            , Just importedKey <- [localImport imported]
            , Just iface <- [Map.lookup importedKey demandByOwner]] $ \(importedKey,decl,iface) -> do
              names <- either (const (liftIO (throwIO (ExecutionSourceUnsupported importedKey)))) pure
                (selectedImportNames (mi_exports iface) (ideclImportList decl))
              pure [key | name <- names, nameOccName name == occurrence
                , Just owner <- [nameModule_maybe name]
                , let key = ownerKey owner, Map.member key demandByOwner]
      providers = [key | ModuleNode _ summary <- mgModSummaries' sourceGraph
        , ms_mod_name summary /= targetName
        , backendGeneratesCode (backend (ms_hspp_opts summary))
        , imported <- ms_textual_imps summary, Just key <- [localImport imported]
        , Map.member key demandByOwner]
  definers <- concat <$> mapM (\(parsedModule,occurrences) -> concat <$> mapM (defining parsedModule) occurrences) quoted
  let roots = if null quoted then [] else Set.toAscList (Set.fromList (providers ++ definers))
  modules <- either (liftIO . throwIO) pure
    (retainedCompilerClosure directory initial admitted interfaces roots)
  let moduleNodes = [ModuleNode (retainedCompilerDependencies selected)
          (retainedCompilerSummary selected) | selected <- modules]
      ordinaryKeys = Set.fromList (map mkNodeKey (mgModSummaries' ordinaryLoad))
      freshProviders = [summary | not (null roots)
        , node@(ModuleNode _ summary) <- flattenSCCs (topSortModuleGraph True sourceGraph Nothing)
        , mkNodeKey node `Set.notMember` ordinaryKeys
        , ms_mod_name summary /= targetName
        , backendGeneratesCode (backend (ms_hspp_opts summary))]
      admittedOwners = Set.fromList [ms_mod (retainedCompilerSummary selected) | selected <- modules]
      excludedKeys = Set.fromList [mkNodeKey (ModuleNode [] (exactInterfaceSummary initial artifact))
        | artifact <- [iface | (iface,_,_) <- scopeInterfaces admitted] ++ scopeValueInterfaces admitted
        , mkModule (stringToUnit (exactUnit artifact)) (mkModuleName (exactModule artifact))
            `Set.notMember` admittedOwners]
      targetKeys = Set.fromList [mkNodeKey node | node@(ModuleNode _ summary) <- mgModSummaries' sourceGraph
        , ms_mod_name summary == targetName]
      blocked = reverseDependencyClosure (sourceLoadDependencyGraph sourceGraph)
        (targetKeys `Set.union` excludedKeys)
  forM_ freshProviders $ \summary -> unless
      (mkNodeKey (ModuleNode [] summary) `Set.notMember` blocked
        && null (ms_srcimps summary)
        && not (any (\case ModuleNode _ boot -> ms_hsc_src boot == HsBootFile && ms_mod boot == ms_mod summary
                           _ -> False) (mgModSummaries' sourceGraph))
        && not (xopt LangExt.StaticPointers (ms_hspp_opts summary))) $
      liftIO (throwIO (ExecutionSourceUnsupported (ownerKey (ms_mod summary))))
  pure (ExactExecutionPlan ordinaryLoad modules freshProviders (mkModuleGraph moduleNodes))

sessionVariant :: CompilePurpose -> SessionScope -> IO PipelineVariant
sessionVariant purpose scope = do
  let effectivePurpose = originalPurpose purpose
  exact <- case purposeExactScope purpose of
    Just admitted -> do
      -- Bind the captured input owner to this SessionScope offer. Current
      -- package selection remains environment-specific; terminal publication
      -- independently observes original-path and manifest drift.
      unless (ssExactScope scope == Just (scopeManifestPath admitted))
        (ioError (userError "planned declaration leaves its original compiler offer"))
      pure (Just admitted)
    Nothing -> traverse (\manifest -> readExactScope manifest >>= either (ioError . userError) pure)
      (ssExactScope scope)
  let previewPurpose = case effectivePurpose of
        HostActivationPreviewCompile signature -> Just signature
        _ -> Nothing
      previewAdmission = previewInputSignature <$> (exact >>= scopeActivationPreview)
  unless (previewPurpose == previewAdmission)
    (fail "activation preview has another compiler purpose")
  captureRoute <- importCaptureRoute purpose
  -- The injected source-less @Val.G<g>@ modules: excluded from the
  -- downsweep (no source to summarise) — a deferred module's @import@ of
  -- them resolves from the HPT entry 'beforeModulePhaseEnvironment' registers immediately
  -- before the importing source module is compiled.
  let excludedVal = map renderSessionModule (ssValIfaces scope)
      excludedExact = [mkModuleName (exactModule iface)
        | admitted <- maybe [] pure exact, (iface, _, _) <- scopeInterfaces admitted]
      excludedOwners = excludedVal ++ excludedExact
  pure PipelineVariant
   { pvLabel = "runSessionPipeline"
   , pvPurpose = purpose
   , pvExactScope = exact
   , pvSourceRoute = FilesystemRoute
   , pvWorldOriginalBindings = Map.empty
   , pvWorldCompletedDependencies = Nothing
   , pvDependencyBasis = Nothing
   , pvWorldOperand = Nothing
   , pvHostBindingTypeInputs = \_ -> pure []
   , pvCompilerProducer = Nothing
   , pvImportCapture = captureRoute
   , pvGeneratedInstanceCheck = generatedInstanceRecipe purpose
   , pvDownsweepExcludes = excludedOwners
   , pvTransformParsed = \_ _ targetModName' env summary parsed -> do
       transformed <- transformFor purpose targetModName' env summary parsed
       case scopeRequestTypes =<< exact of
         Just (recipe, signatures) | ms_mod_name summary == targetModName' ->
           rewriteRequestTypes env recipe signatures transformed
         _ -> pure transformed
   , pvPlan = \_worldSources interfaceViews timing targetModName' observation modGraphRaw selectedExact resolved -> do
      compilerViewDirectory <- liftIO (compilerInterfaceDirectory interfaceViews)
      current <- getSession
      let targetKeys = Set.fromList [mkNodeKey node
            | node@(ModuleNode _ summary) <- mgModSummaries' modGraphRaw
            , ms_mod_name summary == targetModName']
          excludedKeys = Set.fromList [mkNodeKey (ModuleNode [] (exactInterfaceSummary current artifact))
            | admitted <- maybe [] pure selectedExact
            , artifact <- map (\(iface,_,_) -> iface) (scopeInterfaces admitted) ++ scopeValueInterfaces admitted]
            `Set.union` Set.fromList [NodeKey_Module
                (ModNodeKeyWithUid (GWIB name NotBoot) (homeUnitId (hsc_home_unit current)))
              | name <- excludedVal]
          deferredMods = reverseDependencyClosure (sourceLoadDependencyGraph modGraphRaw)
            (targetKeys `Set.union` excludedKeys)
          depGraph = mkModuleGraph
            [node | node <- mgModSummaries' modGraphRaw, mkNodeKey node `Set.notMember` deferredMods]
      injectedRef <- liftIO (newIORef Set.empty)
      injectedInterfacesRef <- liftIO (newIORef [])
      originalHooks <- hsc_hooks <$> getSession
      verifiedClosureRef <- liftIO (newIORef Nothing)
      checkedValueAuthorityRef <- liftIO (newIORef noCheckedValueImports)
      injectMsRef <- liftIO (newIORef (0 :: Integer))
      plannedExecution <- case selectedExact of
        Nothing -> pure (SourceExactExecution (ExactExecutionPlan depGraph [] [] modGraphRaw))
        Just admitted -> do
          env <- getSession
          let originals = [iface | (iface,_,_) <- scopeInterfaces admitted]
              values = scopeValueInterfaces admitted
          closure' <- liftIO (readScopedInterfaceClosure env admitted originals values)
            >>= either (liftIO . ioError . userError) pure
          interfaces <- either (liftIO . ioError . userError) pure (selectVerifiedExactInterfaces closure' originals)
          checkedValues <- either (liftIO . ioError . userError) pure
            (checkedValueImportAuthorityFromVerified closure' values)
          liftIO (writeIORef checkedValueAuthorityRef checkedValues)
          checkedInterfaces <- either (liftIO . ioError . userError) pure
            (selectVerifiedValueInterfaces closure' values)
          selectedInputs <- either (liftIO . throwIO) pure (selectCapturedInterfaceInputs closure' originals)
          hydratedOwner <- liftIO (hydrateInterfaceInputs env selectedInputs)
          let hydrated = hydratedExactEnvironment hydratedOwner
          liftIO (validateEnvironmentFamilies hydrated)
          let byOwner = Map.fromList [((exactUnit iface,exactModule iface),iface) | (iface,_) <- interfaces]
              lexical = [(iface,imports) | (owner,imports) <- scopeLexical admitted
                , Just iface <- [Map.lookup owner byOwner]]
          scaffold <- case generatedRecipe purpose of
            Nothing -> pure noGeneratedScaffoldImports
            Just recipe -> do
              (whole,driver) <- either (liftIO . fail) pure (generatedImportDriver resolved)
              liftIO (readGeneratedScaffoldImportAuthority closure'
                recipe whole driver modGraphRaw hydrated)
                >>= either (liftIO . fail) pure
          preflight <- liftIO (installLexicalInterfaces interfaceViews hydratedOwner
            (ExactLexicalInputs observation modGraphRaw lexical checkedValues scaffold))
          installed <- either (liftIO . ioError . userError) pure preflight
          setSession (installedLexicalEnvironment installed)
          liftIO (writeIORef verifiedClosureRef (Just closure'))
          execution <- planExactExecutionLoad compilerViewDirectory admitted interfaces checkedInterfaces targetModName'
            (matchedImportDriver resolved) modGraphRaw depGraph
          pure (InstalledExactExecution execution installed)
      let executionPlan = exactExecutionPlan plannedExecution
          executionModules = executionOriginalModules executionPlan
      liftIO $ do
        emitCount timing "exact_execution_original_load_owners" (toInteger (length executionModules))
        emitCount timing "exact_execution_fresh_provider_compiles" (toInteger (length (executionFreshProviders executionPlan)))
      pure PhaseEnvironmentPlan
        -- Compile the turn's home-package SOURCE dependencies
        -- (@Tidepool.Prelude@, @Tidepool.Effects@, @Lib.G<g>@) into the HPT,
        -- but NOT the turn target itself. LoadAllTargets on depGraph (target
        -- filtered out above) — equivalent to the old @LoadDependenciesOf@
        -- but without compiling the target prematurely.
        { pepLoadGraph = executionLoadGraph executionPlan
        , pepSummaries =
            [ ms | ModuleNode _ ms <- flattenSCCs (topSortModuleGraph True modGraphRaw Nothing) ]
          -- Reached only once a session has a prior binding to inject
          -- ('isSessionScopeActive'); every such turn's wrapper compiles a
          -- target literally named @__result@ (scaffold-reserved, never
          -- @result@).
        , pepKeepPrivateResult = effectivePurpose == OriginalDeclarationCompile
        , pepResultBinders = [scaffoldTargetName, scaffoldOutputBase]
        , pepRegime = SessionPhaseEnvironment SessionPhasePlan
            { smpViews=interfaceViews,smpObservation=observation,smpGraph=modGraphRaw
            , smpScope=scope,smpSelectedExact=selectedExact,smpDeferredMods=deferredMods
            , smpInjected=injectedRef,smpCaptures=injectedInterfacesRef
            , smpVerifiedClosure=verifiedClosureRef,smpInjectMs=injectMsRef
            , smpExecution=plannedExecution,smpOriginalHooks=originalHooks
            , smpCheckedAuthority=checkedValueAuthorityRef,smpTiming=timing
            }
        }
   }

-- | Render the exact type held by the typechecked environment before the
-- executable pipeline can simplify the binding away.
capturedBindingDisplay :: String -> TcGblEnv -> Maybe String
capturedBindingDisplay occurrence tcg =
  renderWithContext defaultSDocContext . ppr <$> capturedBindingType occurrence tcg

-- | Compiler-only inspection bindings are not part of a module's public API.
-- GHC can omit them from the target reader/type environments after a session
-- interface registration, even though it accepted their typed syntax. The
-- typechecked source is the exact owner of those local generated binders;
-- retain only their Ids for the immediate inspection request. This includes
-- the effect-row sentinel, @:type@ probes, and the type-search binder:
-- all are target-local and must not be resolved back through an intentionally
-- elided target interface.
capturedInspectionProbes :: TcGblEnv -> Map.Map String Id
capturedInspectionProbes tcg = Map.fromList
  [ (occurrence, identifier)
  | identifier <- typeEnvIds (tcg_type_env tcg)
      ++ collectDataIds (tcg_binds tcg)
  , let occurrence = occNameString (nameOccName (idName identifier))
  , occurrence == "__tidepool_inspection_row"
      || occurrence == "__tidepool_type_search_query"
      || "__tidepool_inspect_" `isPrefixOf` occurrence
  ]

-- | Harvest the compiler-reserved aliases that the whole-cell source builder
-- places immediately after statement binders. They are local to a @do@
-- expression, so unlike inspection probes they never appear in
-- 'tcg_type_env'. Walking the typechecked bind tree is the owning GHC
-- boundary: every occurrence of one alias carries the same zonked 'Id', and
-- the map removes repeated occurrences without relying on source spelling for
-- identity.
capturedCellBinderPins :: HscEnv -> TcGblEnv -> [CheckedBinderPin]
capturedCellBinderPins hsc tcg =
  [ CheckedBinderPin
      { checkedPinKey = occurrence
      , checkedPinType = renderCellPinType names stableType
      , checkedPinHeads = nominalHeadsOfType stableType
      }
  | (occurrence, identifier) <- Map.toAscList unique
  , let stableType = stabilizeEffectRows (idType identifier)
  ]
  where
    names = mkNamePprCtx (PromTickCtx True True) (hsc_unit_env hsc) (tcg_rdr_env tcg)
    unique = Map.fromList
      [ (occurrence, identifier)
      | identifier <- collectDataIds (tcg_binds tcg)
      , let occurrence = occNameString (nameOccName (idName identifier))
      , "__tidepool_cell_pin_" `isPrefixOf` occurrence
      ]

-- Diagnostic types retain their defining generation when another declaration
-- shadows the same occurrence. These strings never become signature authority.
renderCellPinType :: NamePprCtx -> Type -> String
renderCellPinType originalNames = renderWithContext context . ppr
  where
    context = defaultSDocContext
      { sdocStyle = mkUserStyle (cellPinNameContext originalNames) AllTheWay }

cellPinNameContext :: NamePprCtx -> NamePprCtx
cellPinNameContext originalNames = originalNames
  { queryQualifyName = \modu occurrence ->
      case parseSessionModule (moduleNameString (moduleName modu)) of
        Just _ -> NameQual (moduleName modu)
        Nothing -> queryQualifyName originalNames modu occurrence
  }

-- Stop at an 'Id': descending through its type/name graph is both unnecessary
-- and dramatically larger than the typechecked syntax tree that owns it.
collectDataIds :: Data value => value -> [Id]
collectDataIds value =
  case cast value of
    Just identifier -> [identifier]
    Nothing -> concat (gmapQ collectDataIds value)

-- | Read the GHC 'Type' (NOT a rendered string) of the named top-level binding
-- out of a module's typechecked type env. Binding mode uses it to grab
-- the @result@ binding's @Eff stack T@ type so 'stripMonadHead' can recover the
-- bound value's type @T@ for the thin session iface + the BoundBinder sidecar.
-- 'Nothing' when no such binder exists (every non-bind extraction).
capturedBindingType :: String -> TcGblEnv -> Maybe Type
capturedBindingType occ tcg =
  case [ i | i <- typeEnvIds (tcg_type_env tcg)
           , occNameString (nameOccName (idName i)) == occ ] of
    (i:_) -> Just (idType i)
    []    -> Nothing

-- | Strip a monadic head off a bind target's type: @Eff stack T@ → @T@,
-- @M a@ → @a@. Peel leading quantifiers and constraints only long enough to
-- reach the monadic body, then put them back around the result. Dropping them
-- produces an invalid thin interface whenever GHC legitimately generalizes a
-- returned value (a phantom protocol parameter on an 'ActorRef' exposed this
-- bug as an out-of-scope interface variable).
stripMonadHead :: Type -> Type
stripMonadHead ty =
  let (binders, constraints, body) = tcSplitSigmaTy ty
      result = case splitAppTy_maybe body of
        Just (_, res) -> res
        Nothing       -> body
  in mkInvisForAllTys
       (map (mkTyVarBinder SpecifiedSpec) binders)
       (mkInvisFunTys constraints result)

-- | Is the bound value a CLOSURE (Tier1) rather than first-order data (Tier0)?
-- True iff @T@ (after stripping its own foralls/context) IS a function type,
-- OR MENTIONS one anywhere in its structure — a type application argument, a
-- newtype's representation, or a data constructor field, walked transitively
-- (visited-set keyed on 'TyCon', so a recursive type terminates instead of
-- looping). The
-- wider check matters because Tier0 forces the bound value to normal form
-- before tenuring: a record with a function FIELD (e.g. a companion "mounted
-- value" carrying an applied handler) is not itself a
-- function type, but deep-forcing it would try to force through the
-- function field and crash — it needs the SAME store-as-is treatment a bare
-- function gets.
--
-- 'goTc' also special-cases the arrow TyCon itself. A HIGHER-KINDED field
-- instantiated at a partially-applied arrow (@data Box f = Box (f Int)@ at
-- @f = (->) Bool@) reaches 'goT' as one of @Box@'s own outer type
-- arguments — the CONCRETE @(->) Bool@, not @Box@'s abstract, unsubstituted
-- field declaration @f Int@ (which 'dataConRepArgTys' can never resolve to
-- a function regardless of what @f@ is instantiated to, and correctly so —
-- it is genuinely opaque without that instantiation). A SATURATED arrow
-- always normalizes to GHC's own @FunTy@ sugar (an invariant GHC itself
-- maintains — see "Representation of function types" in @GHC.Core.Type@)
-- and is already caught by 'splitFunTy_maybe' above; only a PARTIAL
-- application like @(->) Bool@ survives as a bare @TyConApp@ of the
-- primitive arrow TyCon, which has neither a newtype representation nor
-- DataCons — so before this case it fell through both 'goTc' checks to
-- 'False', misclassifying the whole @Box@ value as Tier0 and crashing the
-- same deep-force this function exists to prevent.
isClosureType :: Type -> Bool
isClosureType = goT emptyUniqSet
  where
    goT :: UniqSet TyCon -> Type -> Bool
    goT visited ty =
      let (_, constraints, body) = tcSplitSigmaTy ty
      -- Class dictionaries are value arguments even when the result is a
      -- scalar (@forall a. Num a => a@). Type binders and primitive equality
      -- evidence erase; they alone do not make a runtime closure. Inspect
      -- nested sigma types too, including polymorphic constructor fields.
      in any (not . isCoVarType) constraints || goBody visited body

    goBody :: UniqSet TyCon -> Type -> Bool
    goBody visited ty
      | Just{} <- splitFunTy_maybe ty = True
      | Just (tc, tyArgs) <- splitTyConApp_maybe ty = any (goT visited) tyArgs || goTc visited tc
      | otherwise = False

    goTc :: UniqSet TyCon -> TyCon -> Bool
    goTc visited tc
      | tc `elementOfUniqSet` visited = False
      | tyConUnique tc == fUNTyConKey || tyConUnique tc == unrestrictedFunTyConKey = True
      | otherwise =
          let visited' = addOneToUniqSet visited tc
              newtypeHit = case unwrapNewTyCon_maybe tc of
                Just (_tvs, reprTy, _coax) -> goT visited' reprTy
                Nothing -> False
              -- The worker fields include stored constructor dictionaries;
              -- source argument types omit them. Primitive coercion evidence
              -- has zero runtime width and does not need opaque retention.
              fieldHit = case tyConDataCons_maybe tc of
                Just dcs -> any (\dc -> any (\(Scaled _ ft) -> not (isCoVarType ft) && goT visited' ft)
                                             (dataConRepArgTys dc)) dcs
                Nothing -> False
          in newtypeHit || fieldHit

-- | Split a tuple type into its component types. @(T1, T2, ..., Tn)@ → @Just
-- [T1, T2, ..., Tn]@. Returns @Nothing@ for non-tuple types (constructors,
-- newtypes, function types, etc.). Used by the multi-binder bind path to verify
-- that an N-name bind has an N-tuple return type.
splitTupleType :: Type -> Maybe [Type]
splitTupleType ty =
  let (_, _, body) = tcSplitSigmaTy ty
  in case splitTyConApp_maybe body of
       Just (tc, args) | isTupleTyCon tc -> Just args
       _                                  -> Nothing

-- | Render a 'Type' to a display string (for the @typeDisplay@ field / @:t@),
-- the same 'ppr' pattern as 'capturedUserType'.
renderType :: Type -> String
renderType ty = renderWithContext defaultSDocContext (ppr ty)

-- | A home module needs prepared STG if it is @target@ or transitively occurs
-- as a resolved 'Var' in the target's desugared Core. Desugaring includes
-- resolved dictionaries, retaining instance-only dependencies that source
-- used-name tracking would miss. Optimization may erase these edges.
reachableModuleClosure :: ModuleName -> Map.Map ModuleName (Set.Set ModuleName) -> Set.Set ModuleName
reachableModuleClosure target referencesByMod = go (Set.singleton target) [target]
  where
    known = Map.keysSet referencesByMod
    go visited [] = visited
    go visited (m:ms) = case Map.lookup m referencesByMod of
      Nothing   -> go visited ms
      Just referenced ->
        let refs = referenced `Set.intersection` known
            new  = refs `Set.difference` visited
        in go (visited `Set.union` new) (ms ++ Set.toList new)

-- | The canonical extraction DynFlags transformation, applied to the session
-- flags at startup AND re-applied per-module before extraction.
--
-- Interactive compilation uses -O0. GHC 9.12's @enableCodeGenForTH@ also
-- selects -O0 for home modules needed by splices, but its default interface
-- and unboxing flags differ from the prepared backend's contracts. Re-apply
-- those contracts to each ModSummary's @ms_hspp_opts@ before extraction.
--
-- Surgical: backend/opt-level/gopt only — exactly the fields the TH
-- downgrade touches. Per-module LANGUAGE pragmas already merged into
-- @ms_hspp_opts@ are preserved. Platform spoofing and @importPaths@ are
-- session-setup-only (see runPipeline): re-pinning bare genericPlatform
-- here would strip the platform constants populated at session init.
--
-- Flag contracts:
--   * Keep interface pragmas and exposed unfoldings: imported entry metadata
--     and exact original recovery must remain available independently of the
--     optimization level. RetainedUnfoldings protects retained native bodies.
--   * Preserve automatic unboxing of small strict fields, including imported
--     constructor layouts, without enabling the optimizer. Explicit
--     Opt_UnboxStrictFields remains source-selected, as with the former policy.
--   * FullLaziness and CPR stay disabled; PreparedStg owns CorePrep, STG CSE
--     and linting separately from this frontend optimization policy.
--   * Opt_ShowErrorContext / maxRelevantBinds (this change): every repl/eval
--     turn typechecks the user's expression inside harness scaffolding
--     (@__user@, @__b@, @it@, @toWire@ wrapper bindings). An ambiguity in
--     user code cascades into fallout against that wrapper, and GHC's
--     default renderer appends "In the expression: toWire it / In a stmt
--     of a 'do' block: …" context trails and "Relevant bindings include
--     __b :: f0 (Text, Int) …" lists that name scaffold identifiers the
--     caller never wrote and never asked about — pure noise, unlike
--     hole-fits below (which the caller DID ask about, via a literal `_`).
--     Opt_ShowErrorContext off drops the context trail entirely;
--     maxRelevantBinds = Just 0 drops (or minimizes, GHC may print a
--     "(Some bindings suppressed …)" stub) the relevant-bindings list.
canonicalizeDFlags :: DynFlags -> DynFlags
canonicalizeDFlags dflags =
  -- Keep common partial-pattern and missing-field diagnostics visible without
  -- rejecting otherwise valid Haskell. This pipeline also serves the stateful
  -- workbench, where warnings must not discard an input unit or prevent its
  -- bindings from becoming available to later turns.
  enableDiagnosticWarning Opt_WarnMissingFields $
  enableDiagnosticWarning Opt_WarnIncompletePatterns $
  enableDiagnosticWarning Opt_WarnIncompleteUniPatterns $
  -- Trim machine-channel noise: typed-hole "Valid hole fits include …" lists
  -- are enormous (dozens of candidates) and useless to an LLM caller; the
  -- "Perhaps you meant …" similar-name hints are a separate mechanism and stay.
  -- -fprefer-byte-code (session-wide): when enableCodeGenForTH must provision
  -- a splice's home-module dependencies, provision them as BYTECODE, not native
  -- object code. Set at session init (NOT just per-summary) so GHC's downsweep
  -- — which re-derives each module's backend inside 'load' and ignores a
  -- backend field we patch onto a summary afterwards — chooses the interpreter.
  -- Object-code provisioning emits a .s and shells to the assembler; under the
  -- genericPlatform spoof that .s is x86_64/ELF and the macOS Mach-O assembler
  -- rejects it (`.type …, @object`; x86 mnemonics on aarch64). Bytecode is
  -- architecture-neutral, so the spoof stays confined to compiler lowering while
  -- splices run host-agnostically.
  (`gopt_set` Opt_UseBytecodeRatherThanObjects) $
  -- Valid-hole-fits stay ON: with ~200 stdlib/verb names in scope, "fits"
  -- on a typed hole is the interface's vocabulary-discovery engine (an LLM
  -- writes `_` to ask "what goes here"). The search only runs on hole
  -- errors, never on clean compiles.
  (`gopt_unset` Opt_ShowErrorContext) $
  (`gopt_set` Opt_UnboxSmallStrictFields) $
  (`gopt_unset` Opt_IgnoreInterfacePragmas) $
  (`gopt_unset` Opt_OmitInterfacePragmas) $
  gopt_set (gopt_set (gopt_unset (gopt_unset (updOptLevel 0 $ dflags
        { backend = noBackend
        , ghcLink = NoLink
        , maxRelevantBinds = Just 0
        }) Opt_FullLaziness) Opt_CprAnal)
        Opt_ExposeAllUnfoldings) Opt_ExposeOverloadedUnfoldings

-- | The TH/QQ downsweep must retain its interpreter backend so 'load'' can
-- execute splices. It must nevertheless expose the same physical constructor
-- choices as the later extraction front half. GHC's bang-option construction
-- uses 'Opt_OmitInterfacePragmas' as its automatic-unboxing switch, so copy it
-- with the two unboxing flags from the canonical policy. The remaining TH
-- execution settings stay on the summary produced by downsweep.
canonicalizeRepresentationFlags :: DynFlags -> DynFlags
canonicalizeRepresentationFlags dflags =
  copy Opt_OmitInterfacePragmas . copy Opt_UnboxStrictFields
    . copy Opt_UnboxSmallStrictFields
    . (`gopt_unset` Opt_IgnoreInterfacePragmas) $ dflags
  where
    canonical = canonicalizeDFlags dflags
    copy flag current
      | gopt flag canonical = gopt_set current flag
      | otherwise = gopt_unset current flag

enableDiagnosticWarning :: WarningFlag -> DynFlags -> DynFlags
enableDiagnosticWarning warning = (`wopt_set` warning)
