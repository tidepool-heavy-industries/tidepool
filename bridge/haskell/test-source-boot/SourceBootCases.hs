{-# LANGUAGE PatternSynonyms #-}
module SourceBootCases where

import Tidepool.StageNativeInventory (NativeInventoryError(..), TargetOutputRoots(..), targetProjectionScope, targetOriginalBindings, requiredAdmittedOriginalPackageDemand
  , OriginalDemandSeed(..), emptyOriginalExternalDemand, originalExternalHomeGroups, originalExternalHomeImports
  , originalExternalPackageGlobals, originalExternalPriorHomeGroups)
import Tidepool.GhcPipeline (PhasePreparationWork(..), pprPhasePreparationWork, pprNativeInputBasis)
import Tidepool.RequestCompletion (finishCompletion)
import Tidepool.CompilerRequest
  ( BoundCompilerRequest, withBoundCompilerRequest, boundRequestExactScope, withBoundExactInterfaceTransaction
  , compilePreparedRequest, PreparedCompilationTarget(..), newPreparedCompilationInterfaceArtifacts
  , prepareArtifactsWithIntent, writePreparedRequestProducts
  , PreparedArtifactOutput(..), paProgram, paPackageTarget )
import Tidepool.ExtractRequest
  ( AdmittedWorkerRequest, admitWorkerRequest, WorkerRequest, RequestField(..)
  , RequestDirectory(ProcessDirectory), workerArgv, workerRequestFromArgv )

import Tidepool.ExactScope (newExactInputOwner, commitWorldInputRetention, emptyWorldPayloads, optionalInputByteLimit, exactInputRetentionLimits, reuseSupportEncoding, moduleRowRetention, freshOutputSealFacts, previewOriginalTarget, scopePreviewSourceDomain)
import Tidepool.ArtifactBytes (captureArtifactBytes, artifactSha256, artifactBytes)
import Tidepool.RequestInputs (captureRequestInputTokens, transferRequestInputBodies)
import Tidepool.PreparedStg.Internal (PreparedModule(..), PreparedCoverage(..))
import CandidateExecutionSourcesTest (executionScopeDescriptorChecks)

import ExactScopeV9Test (exactScopeChecks, nativeOriginChecks, candidateCanonicalChecks)

import Test.QuickCheck (quickCheckWithResult, stdArgs, maxSuccess, forAll, sublistOf, choose, classify, conjoin, counterexample, isSuccess)
import Tidepool.OwnedInputTransport (decodeInputAcquisition)
import Tidepool.NativeOriginalCensus qualified as Native
import Tidepool.NativeOriginalCensus (readOriginalNativeCensus, nativeCensusExactGroups, selectNativeCensusGroups)

import SourceBootFixtureSupport

import CandidateGraphDescriptorTest (candidateGraphDescriptorChecks)
import CodecFixtureSupport
import Tidepool.Test.CandidateCodec (OriginalResolutionFixture(..), writeInspectionPurposeCodecFixture, writeOriginalResolutionScopeCodecFixture)
import Tidepool.Test.GenuineCandidate
  ( writeGenuineCandidateManifestFor, writeGenuineMetadataScope, writeGenuineEmptyMetadataScope
  , writeGenuineCandidateNativeScope, writeGenuineCandidateLexicalScope, writeGenuineAuthoredDeclarationScope
  , writeGenuineExecutionScope )

import Codec.CBOR.Write (toStrictByteString)
import Codec.CBOR.Read (deserialiseFromBytes)
import Codec.CBOR.Decoding (decodeListLen, decodeString)
import Codec.CBOR.Term (Term(..), decodeTerm, encodeTerm)
import Data.ByteString.Lazy qualified as BSL
import Data.Bits (testBit, xor)
import Control.Exception (Exception, SomeException, IOException, AsyncException(ThreadKilled), bracket, evaluate, finally, try, fromException, onException, mask, catches, Handler(..), throwIO)
import GHC.Conc (ThreadStatus(..), BlockReason(BlockedOnMVar), threadStatus)
import Tidepool.Logging (withCompilerDiagnostics)
import Control.Concurrent (MVar, forkFinally, yield, forkIO, killThread, myThreadId, throwTo, threadDelay, newEmptyMVar, putMVar, takeMVar)
import Control.Concurrent.MVar (newMVar, modifyMVar_, readMVar, tryReadMVar)
import Data.IntMap.Strict qualified as IntMap
import Control.Monad ((>=>), foldM, forM, forM_, unless, void, when)
import GHC.Clock (getMonotonicTimeNSec)
import Data.Word (Word32, Word64)
import Data.IORef (IORef, mkWeakIORef, newIORef, readIORef, writeIORef, modifyIORef', atomicModifyIORef')
import Crypto.Hash.SHA256 qualified as SHA
import Data.ByteString qualified as BS
import Data.ByteString.Char8 qualified as BSC
import Data.List.NonEmpty qualified as NE
import Data.List (intercalate, nub, isInfixOf, isPrefixOf, isSuffixOf, sort, sortOn, stripPrefix)
import Data.Maybe (mapMaybe, catMaybes, isJust, isNothing, maybeToList)
import Data.Map.Strict qualified as Map
import Data.Set qualified as Set
import Data.Text qualified as T
import Data.Text.Encoding qualified as TE
import GHC (runGhc, getSession, setSession, getSessionDynFlags, setSessionDynFlags, lookupName, TyThing(ATyCon, AnId), SafeHaskellMode(Sf_None), ms_mod, ms_mod_name, ms_location, ms_hsc_src, ms_hspp_buf, ms_hspp_file, ms_hspp_opts, parseModule, typecheckModule, TypecheckedModule(..), ParsedModule(..))
import GHC.Stg.Syntax (GenStgTopBinding(..), GenStgBinding(..))
import GHC (GhcLink(NoLink), LoadHowMuch(LoadAllTargets), SuccessFlag(..), noBackend, guessTarget, setTargets, depanal)
import GHC.Driver.Main (Messager)
import GHC.Driver.Make (load')
import GHC.Utils.TmpFs (TmpFs, initTmpFs, TempFileLifetime(TFL_GhcSession), addFilesToClean)
import GHC.Types.Var.Set (unionVarSet)
import GHC.Core qualified as Core
import GHC.Builtin.Names (ioTyConKey, ioTyConName)
import GHC.Builtin.Types (boolTy, intTy, charTy, stringTy, intDataCon)
import GHC.Core.Type (mkVisFunTyMany, mkTyConApp, mkTyVarTy, mkForAllTy, splitFunTys, splitFunTy_maybe, splitTyConApp_maybe)
import GHC.Core.Multiplicity (pattern ManyTy, scaledThing)
import GHC.Core.TyCo.Compare (eqType)
import GHC.Core.Class (className)
import GHC.Core.InstEnv (instEnvElts, is_cls_nm, is_dfun_name)
import GHC.Core.Predicate (getClassPredTys_maybe)
import GHC.Tc.Utils.TcType (tcSplitSigmaTy)
import GHC.Builtin.Types (liftedTypeKind)
import GHC.Core (maybeUnfoldingTemplate)
import GHC.Core.FVs (exprSomeFreeVarsList)
import GHC.Types.Var (mkTyVar, VarBndr(..), isId)
import GHC.Types.Name.Occurrence (mkTyVarOcc, mkVarOcc)
import GHC.Types.SrcLoc (noSrcSpan, noLoc)
import GHC.Utils.GlobalVars (v_unsafeHasPprDebug)
import Language.Haskell.Syntax.Specificity (ForAllTyFlag(..), Specificity(..))
import GHC.Types.Id (idName, idType, mkSysLocal, setIdName, setIdUnfolding, realIdUnfolding, isDataConWorkId_maybe)
import GHC.Types.Literal (Literal(..), LitNumType(..))
import GHC.Types.Name (nameModule_maybe, getOccString, nameOccName, nameSrcSpan, nameUnique, mkExternalName, mkInternalName)
import GHC.Types.Avail (availNames)
import GHC.Types.TypeEnv (typeEnvIds, lookupTypeEnv)
import GHC.Types.Unique.Supply (mkSplitUniqSupply, takeUniqFromSupply)
import GHC.Types.Unique (getKey, mkUniqueGrimily)
import GHC.Types.Name.Cache (NameCache(..))
import GHC.Utils.Outputable (ppr, showSDocUnsafe, text)
import GHC.Driver.Env (HscEnv(..), hscUpdateFlags, hsc_HPT, hscUpdateHPT, hscEPS)
import GHC.Driver.Env.KnotVars (knotVarElems)
import GHC.Driver.Env.Types (hsc_unit_env)
import GHC.Unit.Env (UnitEnv(..), HomeUnitEnv(..), unitEnv_insert, unitEnv_delete, ue_currentHomeUnitEnv, ue_units)
import GHC.Unit.Info (PackageName(..))
import GHC.Unit.State (lookupPackageName)
import GHC.Data.FastString (fsLit)
import GHC.Unit.External (ExternalUnitCache(..), ExternalPackageState(eps_PIT, eps_inst_env, eps_stats, eps_PTE, eps_iface_bytecode), EpsStats(n_ifaces_in, n_decls_out))
import GHC.Unit.Module.Env (moduleEnvToList, lookupModuleEnv, extendModuleEnv)
import GHC.Iface.Load (loadInterface, WhereFrom(ImportBySystem))
import GHC.Tc.Utils.Monad (initIfaceCheck)
import GHC.Data.Maybe qualified as MaybeErr
import GHC.Unit.Home.ModInfo (HomeModInfo(..), HomeModLinkable(..), lookupHpt, addToHpt, emptyHomePackageTable, filterHpt)
import GHC.Utils.Logger (Logger, initLogger, makeThreadSafe, popLogHook, pushLogHook, logMsg)
import GHC.Unit.Finder (initFinderCache, findExactModule, addHomeModuleToFinder, addModuleToFinder, findImportedModule)
import GHC.Unit.Finder.Types (FinderCache(..), FindResult(..), InstalledFindResult(..))
import GHC.Unit.Module.Location (ml_hi_file, ml_hs_file, ml_obj_file, ml_dyn_obj_file, ml_hie_file)
import GHC.Types.PkgQual (PkgQual(..), RawPkgQual(..))
import Language.Haskell.Syntax.ImpExp (IsBootInterface(..))
import GHC.Types.SourceText (sl_fs)
import GHC.Builtin.Names (gHC_PRIM)
import GHC.Tc.Types (tcg_imports, tcg_type_env, tcg_mod)
import GHC.Unit.Module.Deps (imp_mods, dep_orphs, dep_finsts, Usage(..))
import GHC.Unit.Module.Graph (ModuleGraph, ModuleGraphNode(..), mgModSummaries', mkModuleGraph)
import GHC.Types.SourceFile (HscSource(..))
import Control.Monad.IO.Class (liftIO)
import GHC.Driver.Session (parseDynamicFilePragma, parseDynamicFlagsCmdLine, hasPprDebug
  , DumpFlag(Opt_D_dump_if_trace), GeneralFlag(Opt_IgnoreInterfacePragmas), dopt_set, gopt_set
  , backend, ghcLink, parMakeCount, ParMakeCount(ParMakeThisMany)
  , objectDir, hieDir, importPaths, ghcMode, GhcMode(CompManager, OneShot), targetProfile, wopt_set, xopt, WarningFlag(Opt_WarnMissingSignatures))
import GHC.LanguageExtensions.Type qualified as LangExt
import GHC.Types.Error (isEmptyMessages, MessageClass(MCOutput, MCDiagnostic), Severity(SevError), mkUnknownDiagnostic)
import GHC.Types.SourceError (SourceError)
import GHC.Types.Name.Set (nameSetElemsStable)
import GHC.Driver.Pipeline.Phases (PhaseHook(..))
import GHC.Driver.Hooks (runPhaseHook, hscCompileCoreExprHook, runMetaHook)
import GHC.Iface.Make (mkIfaceTc)
import GHC.Iface.Recomp (MaybeValidated(..), checkOldIface)
import GHC.Iface.Tidy (mkBootModDetailsTc)
import GHC.Iface.Binary (CompressionIFace(..), TraceBinIFace(..), writeBinIface)
import GHC.Unit.Module.ModIface (set_mi_module, mi_module, mi_exports, mi_usages, mi_decls, mi_deps, mi_iface_hash, mi_final_exts)
import GHC.Utils.Fingerprint (fingerprint0)
import GHC.Iface.Syntax (ifaceDeclImplicitBndrs)
import GHC.Unit.Module.ModDetails (md_types, md_insts)
import GHC.Unit.Module.ModGuts (cg_binds)
import GHC.Unit.Module (Module, ModuleName, mkModule, mkModuleName, moduleName, moduleNameSlashes, moduleNameString, moduleUnit)
import GHC.Unit.Types (unitString, unitIdString, stringToUnit, toUnitId, GenWithIsBoot(..), GenUnit(RealUnit), Definite(Definite))
import Numeric (showHex)
import System.Directory
  ( copyFile, createDirectory, createDirectoryIfMissing, createFileLink, removeDirectoryRecursive
  , removeFile, renameFile, listDirectory, doesFileExist, doesDirectoryExist, doesPathExist, getPermissions, setPermissions, executable
  , getModificationTime, setModificationTime, withCurrentDirectory, getCurrentDirectory, makeAbsolute, canonicalizePath )
import System.Environment (setEnv, lookupEnv, unsetEnv)
import System.Exit (ExitCode(..))
import System.FilePath ((</>), (<.>), takeBaseName, takeDirectory, takeExtension, takeFileName, normalise, replaceExtension, addTrailingPathSeparator)
import System.IO (hPutStrLn, hSetFileSize, withBinaryFile, IOMode(WriteMode), stderr, openBinaryTempFile, hClose)
import System.IO.Error (isUserError, isDoesNotExistError, ioeGetErrorString, ioeGetFileName)
import System.Process (readProcessWithExitCode)
import System.Timeout (timeout)
import Tidepool.CompilerProducts
  ( CertifiedOriginalProducts, writeCertifiedProductsKeeping, retainedOriginalInterfaces, certifiedSourceOriginals, certifiedFinalizedArtifacts
  , requireOriginalExecutableGlobals, certifiedExecutionSource, newPreparedOriginalInterfaceArtifacts
  , prepareCompilerProjectionContext, prepareOriginalProducts, admitCurrentOriginalProducts, retainPreparedPackageTargets
  , prepareOriginalProductsWithCache, newOriginalProjectionCollector
  , observeOriginalProjectionWithRecovery, prepareOriginalProductsWithWorklist
  , preparedCurrentOriginalInventory, currentOriginalBinders, currentNativeInventory
  , preparedProductInventory, preparedProductIndex
  , writeCertifiedProductsKeepingWithOriginals, certifiedOriginalProducts
  , validateStagedNativeInputs, stagedOriginalBinders, writeCertifiedSegmentProducts, publishStagedOriginalProducts, validateStagedPriorHomeGroups )
import Tidepool.CertifiedProducts (encodeCertifiedProducts, resolvePackageGlobal, resolvePackageGlobals, captureSelectedPackageWitnesses)
import Tidepool.FinalizedModuleArtifacts
  ( captureFinalizedModuleArtifacts, emptyFinalizedModuleArtifacts, finalizedLocalAdmissions, localFinalizedInterface
  , localFinalizedCore, localFinalizedSourceSha256, revalidateLocalFinalizedAdmissionWith, encodeFinalizedModuleArtifacts )
import Tidepool.BoundedRead (withFileObservations, observeFile)
import Tidepool.FinalizedModule (finalizedHomeModInfo, homeInterfaceUsageOwners, finalizedInterfaceNameCache, sameFinalizedInterfaceOwner)
import Tidepool.ExecutionEncode
  ( prepareModuleProductEncoding, prepareModuleProductEncodingFromGroups, prepareProjectedGroupEncoding
  , ModuleProductGroups(..), encodeModuleProducts, encodeProjectedGroup, moduleProductInput, moduleProductBytes, moduleProductDigest, projectedGroupEncodingInput, projectedGroupEncodingBytes)

import Tidepool.ExecutionProjection
  ( ProjectionContext(..), ProjectionError(..), projectPreparedModuleGroups, projectPreparedModuleGroupsSelected
  , indexedHomeModules, projectPreparedModuleProducts, projectOriginalHomeModuleProducts, preparedModuleProductOutcomes, preparedModuleProductConstructors, preparedModuleProductYieldSites, settleOriginalHomeModuleProductsWithoutOwners, closeUnavailableOriginalGroups, closeUnavailableOriginalModules, preparedTopIdentities, topBinders
  , ReferenceFact(..), preparedModuleReferenceFacts, preparedRootIdentity, projectPrepared, projectPreparedTarget
  , projectRawOriginalHomeModuleProducts, projectSelectedOriginalHomeGroups, projectedGroupWire
  , rawOriginalProductBinders, rawOriginalProductDemands, indexedOriginalRaw
  , beginSupportSelection, extendSupportSelection, finishSupportSelection, issuedProjectionSnapshot, mergeOriginalProjectionSnapshots )
import Tidepool.ExecutionProjection (packageTargetGroups, packageTargetLocalHomeBindings, projectedPackageModule, projectedPackageInterfaceBody)
import Tidepool.ExecutionProjection (newOriginalProjectionCacheWithRowOwner, freezeOriginalProjectionCache, thawOriginalProjectionCache, originalProjectionRowRetention, settledModuleProductRows, encodeSettledModuleProduct)
import Tidepool.ExecutionProjection (OriginalGroupOmission(..), OriginalGroupOmissionReason(..), resolveTextPackageUnit, inheritOriginalProjectionSnapshot, lookupCachedOriginalHomeModuleProducts, projectCachedOriginalHomeModuleProducts, preparedModuleProductEncodings, preparedModuleProductOmissions, newOriginalProjectionCache)
import Tidepool.PreparedStg
  ( capturePreparedPackageInterfaces, filterPreparedBindings, newPreparedBodyCache, PreparedBodyReuse(..), pmIdentityResolver, pmSitedSiblings, newPreparedOriginalModuleTaskPreparer
  , acquirePreparedModuleWithSiteEnvironment, resolvePreparedSiteEnvironment
  , runPreparedModuleTask, thawPreparedBodyCache, restrictPreparedBodySnapshot, mergePreparedBodySnapshots
  , OriginalLowering(IndependentOriginal), newActiveOriginals, shareOriginalLowering
  , newPreparedCanonicalHome, newPreparedExactHome, HomeSharing(..), HomeOffer(..), HomeWork(..), homeWorkFor
  , freezePreparedBodyCache, pmHomeUnit, OriginalInheritance(..), inheritOriginalVersion, newPreparedCanonicalModuleTaskPreparer
  , preparedSiteDependenciesEquivalent )
import Tidepool.GhcPipeline
  ( PreparedModuleObserver(..), PreparedModuleCompletionInputs(..) )
import Tidepool.Timing (ReuseContext(..))
import Tidepool.CompilerExecution (compilerExecutionGrant, withCompilerExecutor, runCompilerTasks, serialCompilerExecutionGrant)
import System.Mem (performGC, performMajorGC)
import System.Mem.Weak (Weak, deRefWeak, mkWeakPtr)
import System.Mem.StableName (makeStableName)
import Tidepool.PreparedFormatting (resolveFormattingAuthority)
import Tidepool.PreparedTime (resolveTimeAuthority)
import Tidepool.PreparedJson (resolveJsonAuthority)
import Tidepool.PreparedSites (SiteRejection(..), resolvePreparedInterfaceSiblings, lookupPreparedVerb, preparedExecutableDependencies)
import Tidepool.SiteClassifier (SiteFailure(..), classifySiteOccurrence)
import Tidepool.EffectSchema (YieldSite(..), SiteType(..), mergeYieldSites)
import GHC.Driver.Config.Finder (initFinderOpts)
import GHC.Driver.Env (hscSetFlags, hsc_home_unit, hsc_HUG, hsc_units, hsc_home_unit_maybe)
import GHC.Unit.Home (isHomeUnit)
import GHC.Core.DataCon (dataConWorkId, dataConTyCon)
import GHC.Core.DataCon qualified as DC
import GHC.Core.TyCon (PromDataConInfo(NoPromInfo))
import Tidepool.ConstructorIdentity (issueConstructor, issuedDataCon, unionIdentityResolvers)
import Tidepool.Metadata
  ( DCMeta(..), MetadataConflict(..), metadataForConstructors, wiredInDataCons
  , BindingFacts, captureBindingFacts, captureSourceBindingFacts, mergeBindingFacts
  , bindingGroupCount, bindingHasIO, bindingHasName, captureBindingModuleReferences )
import GHC.Core.TyCon (tyConUnique)
import GHC.Core.TyCon (tyConDataCons)
import Tidepool.PreparedFacts (PreparedFacts(..), extractPreparedFacts)
import GHC.Types.Name (nameModule_maybe)
import GHC.Types.Var (varName)
import Tidepool.CompileInput (writeCompileInputProof)
import Tidepool.DiagJson (SourceRejection(..), InputRejection(..), DependencyLoadFailure(..), Diag(..), DiagSeverity(..), diagsFromSourceError)
import Tidepool.ExecutionSchema
import Tidepool.DependencyEvidence
  ( DependencyEvidence(..), DependencyModule(..), DependencyImport(..)
  , DependencyResolution(..), ProductAvailability(..), DependencySource(..), sourceEvidence
  , DependencyQualifier(..), renderDependencyQualifier
  , captureDependencySearchPath, dependencyCandidates, DependencyCandidate(LiteralCandidate), dependencyResolutionCandidates
  , selectedFreshHomeRequirements, encodeDependencyEvidence, validateDependencyEvidence )
import Tidepool.ExactHydration
  ( CheckedTemplateInterface(..), CheckedTemplateImports(..), newOriginalInterfaceArtifacts, newOriginalInterfaceArtifactsWithSessionCaptures, originalInterfaceBytes, originalInterfaceBody, ExactIfaceArtifact(..), noCheckedValueImports, CheckedValueImportAuthority, noGeneratedScaffoldImports, projectExactLexicalGraph, exactInterfaceSummary
  , runExactInterfaceOperation, readCheckedValueImportAuthority, readExactIfaceArtifacts, hydrateExactScope, freshExactContext
  , readVerifiedExactIfaceClosure, readVerifiedExactIfaceClosureWithCheckedValues
  , selectVerifiedExactInterfaces, selectVerifiedValueInterfaces, checkedValueImportAuthorityFromVerified
  , selectCapturedInterfaceInputs, hydrateInterfaceInputs, hydratedClosureAsCapturedInputs, hydratedExactInputs, hydratedExactEnvironment, InterfaceInputFailure(..), PhaseHomeOperation(..), PhaseHomeConflictReason(..), ChangedSessionAllocation(..)
  , captureCompletedInterfaceInputs, emptyHydratedInterfaceClosure, hydratedInterfaceProduct
  , retainInstalledInterfaceInputs
  , captureProtectedTemplateImports, renderProtectedTemplateImports
  , generatedScaffoldRecipeWithProtectedImports
  , generatedScaffoldRecipeWithImportRendering
  , ActivationPreviewTarget(..), generatedActivationPreviewRecipe, generatedCheckingTemplateRecipe
  , generatedCheckingTemplateRecipeWithImportRendering )
import Tidepool.TypedSegment.Source
  ( prepareModuleDemand, annotateModuleDemand, moduleInputOccurrences, newSegmentDemandScope
  , moduleImportRequests, moduleDemandCapturedImports )
import Tidepool.ExactHydration (captureGeneratedScaffoldSource, parseCapturedGeneratedImports)
import Tidepool.ImportSyntax (captureImportSyntax, matchDriverImports, beginImportRefinement)
import Tidepool.ExactHydration (newPackageFinderFacts, forkExactContextWithPackageFacts, retainClosedHomeContext, serializeOriginalInterface, ExactContextForkFailure(..))
import Tidepool.ExtractUtil (getLibdir)
import Tidepool.HomeProducts (hydrateCandidateHomeProducts, admittedOriginalProof, admittedOriginalInterface, admittedOriginalModule, lookupCanonicalOriginalInput, CanonicalOriginalBatch(..), captureCanonicalOriginalInputs)
import Tidepool.GhcPipeline
  ( PipelineSelection(..), PreparedPipelineResult, pprPipelineResult, pprModules, pprFrozenSiblings, pprProductInterfaces
  , pprFinalizedModules, pprPackageImports, pprCandidateAdmissions, pprOriginalBindings, pprAcceptedCandidates
  , preparedCandidateOriginal, preparedCandidateProof, preparedCandidateRoots, prHscEnv, prShippedSources, prCanonicalInterfaceAdmissions, prResultType, prCapturedType, prCheckedBinderPins, prWarnings
  , prTargetTcGblEnv, prInjectedSessionInterfaces, CheckedEnvironmentResult(..)
  , preparedFreshDependencies, preparedExactCompilation, preparedHomeRequirements
  , finalizedTidyGuts, FinalizedExecutionFailure(..)
  , retainedCompilerArtifactClosure, retainedCompilerInterface
  , renderType, generatedScaffoldRecipe, activationPreviewInputType
  , CompilePurpose(..), runPipelineSelected, runPipelineSessionSelected, withResidentPipelineSelected
  , withResidentPipelineSelectedRequests, withExactInterfaceTransaction, withResidentCompilerScopes
  , CompilerScope, scopedCompile, scopedRunGhc, scopedNativeProductProvenance
  , scopedReadExactScope, scopedCompileCompleted, completedCompilerResult, completedCompilerRecovery
  , compilerPreparedBodies, compilerOriginalProjections, publishCompilerOnlyRecovery )
import Tidepool.ModuleCandidates (ModuleCandidate(..), CandidateGroup(..), CandidateGlobal(..)
  , readModuleCandidates, readModuleCandidatesWithGraphs, candidateExecutionSources, candidateOriginalIdentity
  , candidateNativeCensusPath, candidateNativeCensusSha256
  , candidateCoreDescriptor, captureCandidateManifest, readCapturedModuleCandidatesWithGraphs)
import Tidepool.OriginalProductRoots (reconcileOriginalProducts, extendReconciledCoverage, unrecoveredExactProducts)
import Tidepool.PackageWitness (observationPackageSource, PackageImportEvidence(..), PackageImportRoot(..), encodePackageImports, emptyPackageImports, decodeCapturedPackageImports, readPackageImports, revalidatePackageImports
  , packageImportRoot, validatePackageImportRoot, withPackageRootObservations
  , packageImportRootWithin, validatePackageImportRootWithin)
import Tidepool.PreparedStg (pmModule, pmCoverage, pmBindings, preparedBindingsWithOrdinals, pmOriginalTopNames, pmYieldSites, pmSiteRejections)
import Tidepool.FatIface (ExactInterfaceFailure(..), readCapturedDefiningInterface, readPackageInterface, newOwnerInterfaceCache, freezeOwnerInterfaceCache, lookupOwnerPackageCatalog)
import Tidepool.Session (SessionScope(..), emptySessionScope, capturedSessionCompilerProduct, injectSessionScopeWithCaptures, renderSessionModule
  , preparedResumeTargetName, preparedApplyEntryTargetName, preparedApplyValueTargetName)
import Tidepool.RetainedUnfoldings (scopeRetainedSummaryHscEnv)
import Tidepool.SessionArtifacts (mkBoundBinders, parseValModule, emitHostBindingInterface)
import Tidepool.DeclarationJoin (HostBindingInterfaceInput(..), BindingInterfacePurpose(..)
  , DeclarationOperation(..), JoinRejection(..), encodeHostBindingInterface, readDeclarationOperation)
import Tidepool.FamilyConsistency (FamilyConsistencyRejection(..))
import Tidepool.Session (injectSessionIfaceWithBindings, sessionHiPath, Generation(..), SessionModule(..), SessionModuleKind(..))
import Tidepool.ImportAdmission
  ( ExactCompilation, compilationScope, compilationSourceSelection, compilationSourceImports
  , compilationExactImports, sourceImportsSnapshot, sourceImportsHomeRoles, writeCheckedExactCompilation )
import Tidepool.ExactScope
  ( ExactScope, scopeManifestPath, scopeRequestSha256, scopeProducerSha256
  , scopeLexical, scopeSourceSelectedOwners, scopeProducts, scopeRecipeOriginals, scopeExecutionGraphs, scopeExecutionOwners, scopePurpose, scopeRequestTypes
  , scopeInterfaces, scopeInterfaceEvidence, scopeAvailableOriginalProducts, nativeFragmentGroups, scopeWithheldNativeBinders, scopeAvailableNativeGroupObservations, scopeHistoricalNativeGroups, scopeNativeSourceRequirements, originalCarrier, scopeNativeOriginalResolution, scopeOriginalBytes, extendExactScopeInputs, extendExactScopeGeneration, ExactScopePurpose(..), ExactScopeOriginal(..), ExactProduct(..), ExactOriginalGroup(..)
  , scopeValueInterfaces, scopeIncludePaths, readExactScope, revalidateExactScope, scopeInterfaceBytes, readScopedInterfaceClosure, validateExactScopeEnvironment
  , ExactScopeRequestFailure(..)
  , CanonicalOrigin(..), canonicalOrigin, isSourceOriginal
  , scopeModuleInterfaceProofs, scopeCanonicalInterfaces, admittedInterfaceSourceSha256, canonicalCoreArtifact, canonicalCorePath, canonicalCoreSha256
  , canonicalCertificatePath, canonicalCertificateSha256, canonicalRequirements
  , ExactInterfaceEvidence(..), SourceSelectedOriginals(..), revalidateSourceSelectedOriginals
  , extendSourceSelectedOriginals, validateCanonicalInterfaceProof, validateCandidateCanonicalInterfaceProof, canonicalSourceImports
  , validateCandidateNativeCensus, CandidateNativeCensusFailure(..)
  , originalGroupFromProjected, normalizeInterfaceEvidence
  , extendExactExecutionSources, extendExactExecutionSourcesWithinBudget, scopeExecutionNativeOwners
  )
import Tidepool.CheckedPrefixImports (hydrateCompletedValueAliases, completedValueAliasIds)
import Tidepool.CheckedCell (CheckedSignature(..), RequestTypeSignatures(..), RequestHelperRecipe(..), captureCheckedSignature, encodeCheckedSignature, decodeCheckedSignature, encodeRequestTypeSignatures
  , readNativeAnnotations, nativeAnnotationHomeOwners
  , captureCheckedTypeWitness, sealCheckedTypeWitness, encodeCheckedTypeWitness, validateCheckedTypeWitnessBytes, resolveCheckedSignature, rewriteHostInputType, rewriteRequestTypes, resolveNativeAnnotations, annotateNativeModule, NativeParsedModule, nativeParsedModule, nativeTypeUses, unannotatedModule, typecheckNativeModule, typecheckNativeModuleWithDiagnostics)
import Tidepool.TurnSource (replaceTemplateMarker, spliceTemplate, preambleImportMarker
  , literalImportRendering, appendImportRendering, replaceImportRendering, importRenderingSource)
import Tidepool.Binders (CheckedBinderPin(..), BoundBinder(..), analyzeCellWithFlags, defaultParserDynFlags, CellSourcePlan(..)
  , SourcePrologue(..), locatedImportsRendering)
import Tidepool.ExecutionSource
  ( WorkerExecutionSource(..)
  , ExecutionSourceIdentity(..), ExecutionSourceOwner(..), ExecutionSourceRef(..), ExecutionSourceGraph(..), executionGraphBytes, executionGraphSha256, ExecutionSourceNode(..)
  , executionSourceClosure, executionSourceOriginalNode, executionSourceOriginalClosure, executionIdentityKey
  , ExecutionSourceFailure(..), ExecutionSourceRecipe(..), issueExecutionSourceRecipe, executionSourceProspectiveReferences
  , executionNodeOriginalResolutions
  , decodeExecutionSourceGraph
  , executionSourceGraphBytesLimit )

counterValues :: String -> String -> [Integer]
counterValues name diagnostics = map parseCount matching
  where
    prefix = "tidepool-count name=" ++ name ++ " "
    matching = [line | line <- lines diagnostics, prefix `isPrefixOf` line]
    parseCount line = case
      [raw | field <- words line, Just raw <- [stripPrefix "count=" field]] of
        [raw] -> case reads raw of
          [(value, "")] -> value
          _ -> error ("invalid count field for " ++ name ++ " in diagnostic: " ++ line)
        _ -> error ("missing or duplicate count field for " ++ name
          ++ " in diagnostic: " ++ line)

counterTotal :: String -> String -> Integer
counterTotal name = sum . counterValues name

bindingFactsObservations :: IO ()
bindingFactsObservations = do
  libdir <- getLibdir
  ioConstructor <- runGhc (Just libdir) $ do
    flags <- getSessionDynFlags
    _ <- setSessionDynFlags flags
    found <- lookupName ioTyConName
    case found of
      Just (ATyCon tc) -> pure tc
      _ -> fail "pinned compiler lacks its IO type constructor"
  let ownerA = mkModule (stringToUnit "main") (mkModuleName "BindingFactsA")
      ownerB = mkModule (stringToUnit "main") (mkModuleName "BindingFactsB")
      ioInt = mkTyConApp ioConstructor [intTy]
      functionIO = mkVisFunTyMany intTy (mkVisFunTyMany boolTy ioInt)
      identifier unique owner spelling external ty =
        let base = mkSysLocal (fsLit spelling) (mkUniqueGrimily unique) ManyTy ty
            name = if external
              then mkExternalName (mkUniqueGrimily unique) owner (mkVarOcc spelling) noSrcSpan
              else mkInternalName (mkUniqueGrimily unique) (mkVarOcc spelling) noSrcSpan
        in setIdName base name
      poisonedRhs = error "binding facts forced a Core RHS"
      dependency =
        [ Core.NonRec (identifier 901 ownerA "same" True intTy) poisonedRhs
        , Core.Rec
            [ (identifier 902 ownerA "private" False intTy, poisonedRhs)
            , (identifier 903 ownerA preparedApplyValueTargetName True functionIO, poisonedRhs)
            ]
        , Core.NonRec (identifier 904 ownerA "function" True functionIO) poisonedRhs
        ]
      target =
        [ Core.Rec
            [ (identifier 905 ownerB preparedApplyEntryTargetName True intTy, poisonedRhs)
            , (identifier 906 ownerB "same" True ioInt, poisonedRhs)
            ]
        , Core.NonRec (identifier 907 ownerB preparedResumeTargetName True intTy) poisonedRhs
        , Core.NonRec (identifier 908 ownerB "private" False ioInt) poisonedRhs
        ]
      binders (Core.NonRec binder _) = [binder]
      binders (Core.Rec pairs) = map fst pairs
      oldBinders = concatMap binders (dependency ++ target)
      oldNames = map getOccString oldBinders
      oldHasIO name = case [idType binder | binder <- oldBinders, getOccString binder == name] of
        ty:_ -> resultHasIO ty
        [] -> False
      resultHasIO ty = case splitTyConApp_maybe ty of
        Just (tc, _) | getKey (tyConUnique tc) == getKey ioTyConKey -> True
        _ -> maybe False (\(_, _, _, result) -> resultHasIO result) (splitFunTy_maybe ty)
      check label expected actual = unless (expected == actual) $
        fail (label ++ ": expected " ++ show expected ++ ", got " ++ show actual)
      expectPoison label facts = do
        result <- try (evaluate facts) :: IO (Either SomeException BindingFacts)
        case result of
          Left _ -> pure ()
          Right _ -> fail (label ++ ": summary WHNF retained a poisoned name or type")
  dependencyFacts <- evaluate (captureSourceBindingFacts dependency)
  targetFacts <- evaluate (captureSourceBindingFacts target)
  let merged = mergeBindingFacts [dependencyFacts, targetFacts]
      canonical = captureBindingFacts (dependency ++ target)
      auxiliary = [preparedResumeTargetName, preparedApplyEntryTargetName, preparedApplyValueTargetName]
      observedAuxiliary = filter (bindingHasName merged) auxiliary
  check "binding group count" (length dependency + length target) (bindingGroupCount merged)
  check "canonical binding group count" (length dependency + length target) (bindingGroupCount canonical)
  check "empty binding group count" 0 (bindingGroupCount (captureBindingFacts []))
  check "fixed auxiliary order" auxiliary observedAuxiliary
  check "source internal ordinal one" True (bindingHasName merged "private_t1")
  check "source internal ordinal three" True (bindingHasName merged "private_t3")
  check "source internal name absent" False (bindingHasName merged "private")
  check "canonical internal name present" True (bindingHasName canonical "private")
  check "first duplicate is pure" False (bindingHasIO merged "same")
  check "reversed duplicate is IO" True
    (bindingHasIO (mergeBindingFacts [targetFacts, dependencyFacts]) "same")
  check "nested function result is IO" True (bindingHasIO merged "function")
  check "missing name has no IO" False (bindingHasIO merged "missing")
  check "missing name absent" False (bindingHasName merged "missing")
  forM_ ("missing" : oldNames) $ \name -> do
    check ("canonical name " ++ name) (name `elem` oldNames) (bindingHasName canonical name)
    check ("canonical IO " ++ name) (oldHasIO name) (bindingHasIO canonical name)
  let poisonedName = setIdName (identifier 909 ownerA "poisonName" True intTy)
        (error "binding facts left a name unevaluated")
      poisonedType = identifier 910 ownerA "poisonType" True
        (error "binding facts left a type unevaluated")
  expectPoison "poisoned later name" (captureBindingFacts
    [Core.NonRec (identifier 911 ownerA "safe" True intTy) poisonedRhs
    ,Core.NonRec poisonedName poisonedRhs])
  expectPoison "poisoned later type" (captureBindingFacts
    [Core.NonRec (identifier 912 ownerA "safe" True intTy) poisonedRhs
    ,Core.NonRec poisonedType poisonedRhs])

  let sameNameA = mkModule (stringToUnit "references-a") (mkModuleName "SameName")
      sameNameB = mkModule (stringToUnit "references-b") (mkModuleName "SameName")
      nestedOwner = mkModule (stringToUnit "references-c") (mkModuleName "Nested")
      external unique owner = setIdUnfolding
        (identifier unique owner "reference" True
          (error "module references forced an identifier type"))
        (error "module references forced an identifier unfolding")
      refA = external 920 sameNameA
      refB = external 921 sameNameB
      refC = external 922 nestedOwner
      local = identifier 923 ownerA "local" False
        (error "module references forced a local identifier type")
      ignoredBinder = error "module references forced a binding/pattern identifier"
      ignoredType = error "module references forced a type expression"
      ignoredCoercion = error "module references forced a coercion"
      nested = Core.App
        (Core.Lam ignoredBinder (Core.Var refA))
        (Core.Let (Core.Rec [(ignoredBinder, Core.Var refB), (ignoredBinder, Core.Var local)])
          (Core.Case (Core.Var refC) ignoredBinder ignoredType
            [Core.Alt (error "module references forced an alternative constructor")
              (error "module references forced alternative binders")
              (Core.Cast (Core.Tick (error "module references forced a tick")
                (Core.App (Core.Var refA) (Core.Type ignoredType))) ignoredCoercion)]))
      referenceBindings =
        [Core.NonRec ignoredBinder nested
        ,Core.Rec [(ignoredBinder, Core.Coercion ignoredCoercion)
                  ,(ignoredBinder, Core.Lit (error "module references forced a literal"))]]
      expectedReferences = Set.fromList [sameNameA, sameNameB, nestedOwner]
  references <- evaluate (captureBindingModuleReferences referenceBindings)
  check "exact RHS modules preserve defining units and nested/recursive references"
    True (expectedReferences == references)
  check "empty RHS modules" True (Set.null (captureBindingModuleReferences []))
  let latePoison = [Core.NonRec ignoredBinder (Core.Var refA)
        ,Core.Rec [(ignoredBinder, Core.Var refB)
                 ,(ignoredBinder, error "module references left a late RHS unevaluated")]]
  lateResult <- try (evaluate (captureBindingModuleReferences latePoison))
    :: IO (Either SomeException (Set.Set Module))
  case lateResult of
    Left _ -> pure ()
    Right _ -> fail "module reference capture WHNF retained an unevaluated late RHS"

exactCompilationCacheSafety :: FilePath -> FilePath -> IO (Maybe Bool)
exactCompilationCacheSafety expectedSource receipt = do
  facts <- readReceiptCodecFacts (takeDirectory receipt) receipt
  pure (if codecReceiptSource facts == expectedSource then Just (codecReceiptCacheSafe facts) else Nothing)

-- Native readiness comes from the issued product inventory, independently of
-- the source compilation's earlier interface-only evidence.
withOriginalProductReceipt :: FilePath -> PreparedPipelineResult -> (a -> CertifiedOriginalProducts) -> IO a -> IO a
withOriginalProductReceipt work prepared certifiedResult action = do
  let directory = work </> ".exact-compilations"
      receipts = doesDirectoryExist directory >>= \exists ->
        if exists then listDirectory directory else pure []
  before <- receipts
  result <- action
  let certified = certifiedResult result
  after <- receipts
  case preparedExactCompilation prepared of
    Nothing -> pure ()
    Just _ -> do
      let added = Set.toList (Set.fromList after `Set.difference` Set.fromList before)
          expected = Set.fromList [(T.unpack unit,T.unpack name)
            | product' <- certifiedOriginalProducts certified
            , let (unit,name,_,_) = moduleProductInput product']
      path <- case added of
        [name] -> pure (directory </> name </> "receipt.cbor")
        _ -> fail "product publication did not issue one physical source receipt"
      facts <- readReceiptCodecFacts work path
      unless (expected `Set.isSubsetOf` Set.fromList (codecReceiptNativeReady facts))
        (fail "physical source receipt lost its certified native readiness")
  pure result

-- One immutable capture supplies SOURCE SCC candidates and a separate ordinary
-- native dependency pair. SOURCE imports cannot issue execution source recipes.
sourceBootReuseAt :: FilePath -> IO ()
sourceBootReuseAt work = do
  forM_ ["CacheEven.hs", "CacheEven.hs-boot", "CacheOdd.hs", "CacheEntry.hs"
        , "NativeScopeBase.hs", "NativeScopeOwner.hs", "SourceBootCapture.hs"] $ \file ->
    copyFile ("test-source-boot/fixtures" </> file) (work </> file)
  cold <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty GeneralCompile Nothing
    (work </> "SourceBootCapture.hs") [work] (Just (work </> "build-products"))
  unless (all (`elem` preparedNames cold) ["CacheEven", "CacheOdd", "CacheEntry"
      , "NativeScopeBase", "NativeScopeOwner", "SourceBootCapture"]
      && null (pprAcceptedCandidates cold)) $
    fail "cold SOURCE graph omitted original defining products"
  let coldWork = pprPhasePreparationWork cold
  unless (passiveCandidateObservations coldWork == 0 && passiveCanonicalObservations coldWork == 0
      && checkedPhasePreparations coldWork > 0 && makePhasePreparations coldWork > 0)
    (fail ("cold SOURCE control lost its actual frontend preparation: " ++ show coldWork))
  unless (dependencyCacheSafe (preparedFreshDependencies cold)
      && dependencySelectionComplete (preparedFreshDependencies cold)) $
    fail "cold SOURCE graph lacks final source/package evidence"
  coldFixture <- capturePreparedFixture work cold
  nativeScope <- writeGenuineCandidateNativeScope ["CacheEven", "CacheOdd"]
    ["NativeScopeBase", "NativeScopeOwner"] work coldFixture
  deliveredScope <- readExactScope nativeScope >>= either fail pure
  unless (Set.fromList (map originalModule (scopeProducts deliveredScope))
      == Set.fromList ["NativeScopeBase", "NativeScopeOwner"]
      && not (null (scopeExecutionGraphs deliveredScope))
      && not (null (scopeExecutionNativeOwners deliveredScope))) $
    fail "genuine ordinary scope omitted original native rows or authenticated execution custody"
  candidates <- readModuleCandidates (manifest work) >>= either fail pure
  unless (Set.fromList (map candidateModule candidates) == Set.fromList ["CacheEven", "CacheOdd"]
      && all (\candidate -> case candidateExecutionSource candidate of
        Nothing -> True
        Just _ -> False) candidates) $
    fail "SOURCE SCC candidate issued unsupported execution source custody"
  putStrLn "SOURCE execution custody: CacheEven/CacheOdd recipes absent; ordinary NativeScopeBase/NativeScopeOwner recipes admitted"
  exactScopeChecks nativeScope
  let nativeOwner = SessionModule LibMod (Generation 1)
      authoredSource = replaceExtension (sessionHiPath work nativeOwner) "hs"
  createDirectoryIfMissing True (takeDirectory authoredSource)
  copyFile "test-source-boot/fixtures/AuthoredScopeG1.hs" authoredSource
  authoredScope <- writeGenuineAuthoredDeclarationScope nativeOwner [work] authoredSource work
  nativeOriginChecks authoredScope
  candidateCanonicalChecks nativeScope (manifest work)
  verifyHydration work cold
  partial <- runPipelineSelected (PreparedProducts (Just (manifest work)))
    (work </> "CacheEven.hs") [work]
  requireRefused "SCC containing the fresh target" partial
  withResidentPipelineSelected [work] $ \compile -> do
    first <- bracket
      ((,) <$> lookupEnv "TIDEPOOL_TIMING" <*> lookupEnv "TIDEPOOL_TIMING_SUMMARY")
      (\(detail,summary) -> maybe (unsetEnv "TIDEPOOL_TIMING") (setEnv "TIDEPOOL_TIMING") detail
        >> maybe (unsetEnv "TIDEPOOL_TIMING_SUMMARY") (setEnv "TIDEPOOL_TIMING_SUMMARY") summary)
      (\_ -> unsetEnv "TIDEPOOL_TIMING" >> unsetEnv "TIDEPOOL_TIMING_SUMMARY" >>
        compile (PreparedProducts (Just (manifest work))) Set.empty GeneralCompile
          Nothing (work </> "CacheEntry.hs") [] Nothing)
    requireReused "first resident request" first
    second <- compile (PreparedProducts (Just (manifest work))) Set.empty GeneralCompile
      Nothing (work </> "CacheEntry.hs") [] Nothing
    requireReused "warm resident request" second
    candidates <- readModuleCandidates (manifest work) >>= either fail pure
    originalProduct <- case [candidateProductPath candidate | candidate <- candidates
      , candidateModule candidate == "CacheEven"] of
      [path] -> pure path
      _ -> fail "genuine SOURCE fixture lost its native product"
    let reuse = compile (PreparedProducts (Just (manifest work))) Set.empty GeneralCompile
          Nothing (work </> "CacheEntry.hs") [] Nothing
    originalBytes <- BS.readFile originalProduct
    (BS.writeFile originalProduct "changed original native bytes" >>
      reuse >>= requireRefused "changed original native product")
      `finally` BS.writeFile originalProduct originalBytes
    reuse >>= requireReused "restored original native product"
    exerciseRefusals work (compile (PreparedProducts (Just (manifest work))) Set.empty
      GeneralCompile Nothing (work </> "CacheEntry.hs") [] Nothing)
  executable <- lookupEnv "TIDEPOOL_TEST_SOURCE_BOOT_CHILD" >>= maybe
    (fail "missing declared source-boot child executable") pure
  (exit, _, errors) <- readProcessWithExitCode executable ["--fresh", work] ""
  unless (exit == ExitSuccess) $ fail ("fresh worker reuse failed: " ++ errors)
  _ <- reuseFresh work >>= requireReused "reuse after refusal"
  putStrLn "SOURCE boot cache: cold, resident, warm, fresh-worker, ABI and CPP refusal passed"

-- Use Make's actual dependency slots and parallel logger. A Messager runs in
-- the module worker after it has acquired its semaphore and local TmpFs.
runMakeProbe :: FilePath -> Int -> [FilePath] -> (Logger -> Logger) -> Messager -> IO SuccessFlag
runMakeProbe work jobs roots logger report = do
  forM_ (nub ("CanonicalDependency.hs" : roots)) $ \name ->
    copyFile ("test-source-boot/fixtures" </> name) (work </> name)
  libdir <- getLibdir
  -- A timeout only bounds a stranded scheduler. Ordering is observable in
  -- the worker and logger hooks, independent of how fast the compiler runs.
  outcome <- timeout 15000000 $ runGhc (Just libdir) $ do
    flags <- getSessionDynFlags
    void $ setSessionDynFlags flags
      { backend = noBackend, ghcLink = NoLink, importPaths = [work]
      , parMakeCount = Just (ParMakeThisMany jobs) }
    targets <- mapM (\name -> guessTarget (work </> name) Nothing Nothing) roots
    setTargets targets
    graph <- depanal [] False
    env <- getSession
    setSession env { hsc_logger = logger (hsc_logger env) }
    load' Nothing LoadAllTargets mkUnknownDiagnostic (Just report) graph
  maybe (fail "Make did not settle") pure outcome

expectMakeException :: (Exception e, Eq e) => e -> IO SuccessFlag -> IO ()
expectMakeException expected action = try action >>= \case
  Left actual | actual == expected -> pure ()
              | otherwise -> throwIO actual
  Right Succeeded -> fail "Make succeeded despite an injected exception"
  Right Failed -> fail "Make converted a worker exception into a source failure"

-- No normal release of the gate is possible before checking the finalizer.
withBlockedMakeTask :: ((IO () -> IO ()) -> IO ()) -> IO ()
withBlockedMakeTask check = do
  gate <- newEmptyMVar
  released <- newEmptyMVar
  let block signal = (signal >> takeMVar gate) `finally` putMVar released ()
  flip finally (putMVar gate ()) $ do
    check block
    joined <- tryReadMVar released
    unless (isJust joined) (fail "Make returned before the blocked worker's finalizer")

data MakeLoggerFault = MakeLoggerFault deriving (Eq, Show)
instance Exception MakeLoggerFault

makeLoggerFailure :: IO ()
makeLoggerFailure = withScratch $ \work -> withBlockedMakeTask $ \block -> do
  sender <- newEmptyMVar
  let report env _ _ _ = block $ do
        myThreadId >>= putMVar sender
        logMsg (hsc_logger env) MCOutput noSrcSpan (text "Make logger probe")
      reject _ _ MCOutput _ _ = do
        worker <- readMVar sender
        logger <- myThreadId
        when (logger == worker) (fail "Make bypassed its parallel log thread")
        throwIO MakeLoggerFault
      reject next flags category location message = next flags category location message
  expectMakeException MakeLoggerFault $
    runMakeProbe work 2 ["CanonicalDependency.hs"] (pushLogHook reject) report

-- Serial death leaves an unstarted dependent whose result will never arrive.
makeSerialWorkerFailure :: IO ()
makeSerialWorkerFailure = withScratch $ \work -> do
  let abort _ (1,2) _ _ = throwIO ThreadKilled
      abort _ _ _ _ = fail "expected the dependency of a two-module graph"
  expectMakeException ThreadKilled $ runMakeProbe work 1 ["CanonicalSource.hs"] id abort

makeWorkerFailure :: IO ()
makeWorkerFailure = withScratch $ \work -> withBlockedMakeTask $ \block -> do
  -- The first independent module cannot finish until Make observes the
  -- second's death.
  entered <- newEmptyMVar
  let report _ (1,2) _ _ = block (putMVar entered ())
      report _ (2,2) _ _ = readMVar entered >> throwIO ThreadKilled
      report _ _ _ _ = fail "expected two independent Make actions"
  expectMakeException ThreadKilled $
    runMakeProbe work 2 ["CanonicalDependency.hs","CanonicalUnusedDependency.hs"] id report

makeInterruptedScratch :: IO ()
makeInterruptedScratch = withScratch $ \work -> withBlockedMakeTask $ \block -> do
  owner <- myThreadId
  let scratch = work </> "worker.tmp"
      report env _ _ _ = block (throwTo owner ThreadKilled)
        `finally` addFilesToClean (hsc_tmpfs env) TFL_GhcSession [scratch]
  BS.writeFile scratch BS.empty
  expectMakeException ThreadKilled $ runMakeProbe work 2 ["CanonicalDependency.hs"] id report
  -- Only runGhc's session cleanup can remove this file before withScratch ends.
  observed <- try (BS.readFile scratch)
  unless (either isDoesNotExistError (const False) observed)
    (fail "Make lost the worker's final scratch registration")

makeOrdinaryFailure :: IO ()
makeOrdinaryFailure = withScratch $ \work -> do
  diagnosed <- newIORef False
  let record _ _ (MCDiagnostic SevError _ _) _ _ = writeIORef diagnosed True
      record next flags category location message = next flags category location message
  result <- runMakeProbe work 2 ["BoundPreparedError.hs","CanonicalDependency.hs"]
    (pushLogHook record) (\_ _ _ _ -> pure ())
  case result of
    Succeeded -> fail "Make accepted a module with a type error"
    Failed -> do
      reported <- readIORef diagnosed
      unless reported (fail "Make returned before the type error was reported")

-- Frozen GHC originals isolate scheduling from source acquisition and retain
-- exact Names, interfaces and defining group ordinals across every schedule.
nativeGraphSchedulingEquality :: IO ()
nativeGraphSchedulingEquality = withTiming $ withScratch $ \work -> do
  let fixtureNames = ["CacheEven.hs", "CacheEven.hs-boot", "CacheOdd.hs", "CacheEntry.hs"
        , "ScheduleShared.hs", "ScheduleLeft.hs", "ScheduleRight.hs"
        , "ScheduleIndependent.hs", "ScheduleEntry.hs"]
      target = work </> "ScheduleEntry.hs"
  forM_ fixtureNames $ \file ->
    copyFile ("test-source-boot/fixtures" </> file) (work </> file)
  produced <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty CertifyHomeProductsCompile
    Nothing target [work] Nothing
  let env = prHscEnv (pprPipelineResult produced)
      interfaces = pprProductInterfaces produced
      originals = sortOn pmModule (pprModules produced)
      targetOwner = mkModule (stringToUnit "main") (mkModuleName "ScheduleEntry")
      expectedNames = Set.fromList (map takeBaseName (filter (not . isInfixOf "hs-boot") fixtureNames))
      ownerName = moduleNameString . moduleName
      summaries = Map.fromList [(ms_mod summary, summary)
        | ModuleNode _ summary <- mgModSummaries' (hsc_mod_graph env), ms_hsc_src summary == HsSrcFile]
      sourceEdges = Set.fromList
        [(dependencyModuleUnit owner, dependencyModuleName owner,
          dependencyImportName imported, dependencyImportBoot imported)
        | owner <- dependencyModules (preparedFreshDependencies produced)
        , imported <- dependencyModuleImports owner]
  unless (Set.fromList (preparedNames produced) == expectedNames
      && Set.fromList [("main", "ScheduleLeft", "ScheduleShared", False)
        , ("main", "ScheduleRight", "ScheduleShared", False)
        , ("main", "CacheEven", "CacheOdd", False)
        , ("main", "CacheOdd", "CacheEven", True)] `Set.isSubsetOf` sourceEdges) $
    fail "real GHC graph lost its shared diamond, unrelated owner or legal SOURCE cycle"
  createDirectory (work </> "oracle")
  (oracleExit,oracleResult,oracleErrors) <- readProcessWithExitCode "ghc"
    ["-v0", "-ignore-dot-ghci", "-outputdir", work </> "oracle", "-i" ++ work
    , target, "-e", "ScheduleEntry.result"] ""
  unless (oracleExit == ExitSuccess && words oracleResult == ["(42,True)"]) $
    fail ("independent GHC semantic oracle failed: " ++ oracleResult ++ oracleErrors)
  context <- prepareCompilerProjectionContext produced Map.empty targetOwner "result" [] Nothing
  siteEnvironment <- resolvePreparedSiteEnvironment env
  let siblings = Map.unions (map pmSitedSiblings originals)
      rawFacts modules = Map.fromList
        [(pmModule prepared, (rawOriginalProductBinders raw, rawOriginalProductDemands raw))
        | prepared <- modules
        , let raw = projectRawOriginalHomeModuleProducts (pprNativeInputBasis produced) env interfaces context prepared]
      referenceFacts = rawFacts originals
      referenceOutcomes modules = preparedModuleProductOutcomes
        (projectOriginalHomeModuleProducts (pprNativeInputBasis produced) env interfaces context Set.empty (sortOn pmModule modules))
      ownerDemands name = maybe Set.empty snd
        (Map.lookup (mkModule (stringToUnit "main") (mkModuleName name)) referenceFacts)
      shared = SymbolIdentity "main" "ScheduleShared" "value" "shared" Nothing
  unless (shared `Set.member` ownerDemands "ScheduleLeft"
      && shared `Set.member` ownerDemands "ScheduleRight") $
    fail "real lowered diamond did not retain both demands for its shared defining owner"
  referenceProgram <- either (fail . show) pure (projectPrepared context originals)
  let boundedSchedule label action = do
        result <- timeout (60 * 1000000) action
        maybe (fail (label ++ " timed out within its executor lifetime and cleanup")) pure result
      exercise label width queue includeAll completeEveryOwner = do
        grant <- either fail pure (compilerExecutionGrant width)
        boundedSchedule label $ (withCompilerExecutor (const (pure ())) grant >=> finishCompletion) $ \executor -> do
          bodyCache <- newPreparedBodyCache
          rawCache <- newOriginalProjectionCollector
          completionOrder <- newIORef []
          workers <- newMVar Set.empty
          releaseFirst <- newEmptyMVar
          let inputs = PreparedModuleCompletionInputs Nothing
                (Set.fromList (map pmModule queue)) siblings (pprNativeInputBasis produced) (ReuseContext 0 "scheduling-fixture") Map.empty Map.empty Nothing
                (prShippedSources (pprPipelineResult produced))
              firstOwner = pmModule (head queue)
              secondOwner = pmModule (queue !! 1)
          (observer,worklist) <- observeOriginalProjectionWithRecovery rawCache bodyCache executor
            Map.empty [] Nothing env interfaces targetOwner Nothing inputs
          tasks <- forM queue $ \original -> do
            let owner = pmModule original
            summary <- maybe (fail (label ++ " omitted its exact GHC source summary")) pure
              (Map.lookup owner summaries)
            finalized <- maybe (fail (label ++ " omitted its finalized GHC owner")) pure
              (Map.lookup (moduleName owner) (pprFinalizedModules produced))
            unless (mi_module (hm_iface (finalizedHomeModInfo finalized)) == owner) $
              fail (label ++ " reassigned a finalized interface owner")
            task <- acquirePreparedModuleWithSiteEnvironment siteEnvironment
              (scopeRetainedSummaryHscEnv summary env) (ms_location summary) siblings finalized
            pure (owner,task)
          prepared <- runCompilerTasks executor
            (\(owner,task) -> do
              thread <- myThreadId
              modifyMVar_ workers (pure . Set.insert thread)
              value <- runPreparedModuleTask task
              observePreparedModule observer value
              -- Independent jobs finish before incorporation. Force the first
              -- queued owner to settle after the second without timing races.
              when (width > 1 && owner == firstOwner) (takeMVar releaseFirst)
              pure value)
            (\(owner,_) value -> do
              modifyIORef' completionOrder (++ [owner])
              when (width > 1 && owner == secondOwner) (putMVar releaseFirst ())
              when (completeEveryOwner || owner /= firstOwner)
                (completedPreparedModule observer value)) tasks
          order <- readIORef completionOrder
          threads <- readMVar workers
          unless (Set.fromList order == Set.fromList (map pmModule queue)
              && length order == length queue
              && (if width == 1 then order == map pmModule queue else
                length (takeWhile (/= secondOwner) order) < length (takeWhile (/= firstOwner) order)
                  && Set.size threads >= 2)) $
            fail (label ++ " did not exercise its declared actual completion order and workers")
          hPutStrLn stderr ("native-graph-schedule label=" ++ label ++ " width=" ++ show width
            ++ " workers=" ++ show (Set.size threads) ++ " completed=" ++ show (map ownerName order))
          (products,settlementDiagnostics) <- captureDiagnostics $
            prepareOriginalProductsWithWorklist worklist env Nothing interfaces context Set.empty prepared
          let projected = counterValues "original_raw_projected_modules" settlementDiagnostics
              hits = counterValues "original_raw_cache_hits" settlementDiagnostics
              owners = fromIntegral (length queue)
              adoptedWithoutFallback = projected == [owners] && hits == [0]
          -- Each schedule begins with empty caches. The observer projects every
          -- source once; an adopted completion-grown worklist retains that census.
          -- A fallback instead replays those same inputs as raw cache hits.
          if completeEveryOwner
            then unless adoptedWithoutFallback $
              fail (label ++ " settled through fallback instead of its completion-grown worklist: "
                ++ settlementDiagnostics)
            else unless (not adoptedWithoutFallback && projected == [0] && hits == [owners]) $
              fail (label ++ " did not detect the deliberately omitted completion: " ++ settlementDiagnostics)
          hPutStrLn stderr ("native-graph-settlement label=" ++ label
            ++ " projected=" ++ show projected ++ " cache_hits=" ++ show hits
            ++ " adopted=" ++ show adoptedWithoutFallback)
          unless (rawFacts prepared == rawFacts queue
              && preparedModuleProductOutcomes (preparedProductInventory products) == referenceOutcomes queue) $
            fail (label ++ " changed defining identities, group ordinals, native demands or settled products")
          when includeAll $ do
            -- Module traversal order is incidental; nominal identities and
            -- every defining group's order and complete semantic body remain exact.
            program <- either (fail . show) pure (projectPrepared context (sortOn pmModule prepared))
            unless (program == referenceProgram) $
              fail (label ++ " changed the semantic execution wire program")
          pure products
  _ <- exercise "serial" 1 originals True True
  _ <- exercise "reverse width 2" 2 (reverse originals) True True
  _ <- exercise "rotated width 4" 4 (drop 3 originals ++ take 3 originals) True True
  _ <- exercise "omitted completion width 2" 2 (reverse originals) True False
  let withoutShared = filter ((/= "ScheduleShared") . ownerName . pmModule) originals
      refused = referenceOutcomes withoutShared
      outcome name = lookup (mkModule (stringToUnit "main") (mkModuleName name)) refused
  unless (case (outcome "ScheduleLeft",outcome "ScheduleRight",outcome "ScheduleIndependent") of
      (Just (Left (UnavailableOriginalHomeDependencies _)),
       Just (Left (UnavailableOriginalHomeDependencies _)), Just (Right groups)) -> not (null groups)
      _ -> False) $
    fail "independent recomputation did not refuse both shared-owner consumers and preserve the unrelated owner"
  _ <- exercise "missing shared width 2" 2 (reverse withoutShared) False True
  putStrLn "native graph scheduling: bounded serial/reverse2/rotated4 adopted exact groups and demands; omitted completion detected, shared diamond, SOURCE cycle, GHC(42,True) and missing-owner isolation passed"

-- One GHC capture supplies a genuine graph larger than the metadata envelope.
-- Candidate and scope delivery use their existing canonical Rust owners.
candidateGraphDescriptorsAt :: FilePath -> IO ()
candidateGraphDescriptorsAt work = do
  forM_ ["NativeScopeBase.hs", "NativeScopeOwner.hs", "NativeScopeCapture.hs"] $ \file ->
    copyFile ("test-source-boot/fixtures" </> file) (work </> file)
  let source = work </> "NativeScopeCapture.hs"
      owners = Set.fromList ["NativeScopeBase", "NativeScopeOwner"]
  BS.appendFile source (BSC.pack ("\n--" ++ replicate (4*1024*1024) ' ' ++ "\n"))
  original <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty GeneralCompile
    Nothing source [work] (Just (work </> "build-products"))
  originalFixture <- capturePreparedFixture work original
  scopePath <- writeGenuineCandidateNativeScope (Set.toAscList owners) (Set.toAscList owners)
    work originalFixture
  candidateGraphDescriptorChecks scopePath (manifest work)
  executionScopeDescriptorChecks scopePath
  candidateCanonicalChecks scopePath (manifest work)
  accepted <- runPipelineSelected (PreparedProducts (Just (manifest work))) source [work]
  unless (Set.fromList (map candidateModule (pprAcceptedCandidates accepted)) == owners
      && Set.null (owners `Set.intersection` Set.fromList (preparedNames accepted))) $
    fail "genuine graph above four MiB lost actual candidate reuse"
  let admissions = prCanonicalInterfaceAdmissions (pprPipelineResult accepted)
  unless (Map.keysSet admissions == Set.fromList [("main",name) | name <- Set.toList owners]) $
    fail "candidate hydration did not retain exactly its issuing canonical admissions"
  forM_ (Set.toList owners) $ \name -> do
    sourceBytes <- BS.readFile (work </> name <.> "hs")
    unless (fmap admittedInterfaceSourceSha256 (Map.lookup ("main",name) admissions)
        == Just (digest sourceBytes)) $
      fail "recovered candidate authority lost its independently hashed original source"
  putStrLn "candidate graph descriptors: genuine bounded offer and actual dependency reuse passed"

-- Load provenance is local to a request; retained owners and source changes
-- must still govern the next exact frontend.
checkedValueImports :: IO ()
checkedValueImports = withScratch $ \work -> do
  let valueName = mkModuleName "Tidepool.Session.Val.G2"
      valueDirectory = work </> "Tidepool/Session/Val"
      hi = work </> "checked-value.hi"
  createDirectoryIfMissing True valueDirectory
  copyFile "test-source-boot/fixtures/CheckedValueG2.hs" (valueDirectory </> "G2.hs")
  copyFile "test-source-boot/fixtures/CheckedValueConsumer.hs" (work </> "CheckedValueConsumer.hs")
  compiled <- runPipelineSelected (PreparedProducts Nothing) (work </> "CheckedValueConsumer.hs") [work]
  let producer = prHscEnv (pprPipelineResult compiled)
      consumers = [ModuleNode [] summary
        | ModuleNode _ summary <- mgModSummaries' (hsc_mod_graph producer)
        , ms_mod_name summary == mkModuleName "CheckedValueConsumer"]
      sourceGraph = mkModuleGraph consumers
  iface <- maybe (fail "checked value fixture omitted its interface") pure
    (Map.lookup valueName (pprProductInterfaces compiled))
  writeBinIface (targetProfile (hsc_dflags producer)) QuietBinIFace NormalCompression hi iface
  bytes <- BS.readFile hi
  let artifact = ExactIfaceArtifact "main" "Tidepool.Session.Val.G2" hi (digest bytes) []
  fresh <- freshExactContext producer
  verified <- readCheckedValueImportAuthority fresh [artifact] >>= either fail pure
  present <- either fail (pure . fst) (projectExactLexicalGraph sourceGraph [] verified noGeneratedScaffoldImports producer)
  absent <- either fail (pure . fst) (projectExactLexicalGraph sourceGraph [] verified noGeneratedScaffoldImports fresh)
  unless ([ms_mod_name summary | ModuleNode _ summary <- mgModSummaries' (hsc_mod_graph present)]
      == [mkModuleName "CheckedValueConsumer"]
      && case lookupHpt (hsc_HPT absent) valueName of Nothing -> True; Just _ -> False) $
    fail "checked value import authority installed a value or added a lexical implementation"
  let unverified = projectExactLexicalGraph sourceGraph [] noCheckedValueImports noGeneratedScaffoldImports producer
  unless (case unverified of Left _ -> True; Right _ -> False) $
    fail "an HPT value without checked import authority became importable"
  let collision = projectExactLexicalGraph (hsc_mod_graph producer) [] verified noGeneratedScaffoldImports producer
  unless (case collision of Left _ -> True; Right _ -> False) $
    fail "checked value authority admitted a fresh source owner"
  forM_ [artifact { exactModule = "Tidepool.Session.Val.G3" }
    , artifact { exactSha256 = replicate 64 '0' }
    , artifact { exactPath = hi ++ ".missing" }
    , artifact { exactModule = "CheckedValueConsumer" }] $ \changed -> do
      refused <- readCheckedValueImportAuthority fresh [changed]
      unless (case refused of Left _ -> True; Right _ -> False) $
        fail "checked value import accepted a missing, changed or wrong-owner proof"
  captured <- readExactIfaceArtifacts absent [artifact] >>= either fail pure
  injected <- hydrateExactScope absent captured
  libdir <- getLibdir
  runGhc (Just libdir) $ do
    setSession injected
    case consumers of
      [ModuleNode _ summary] -> void (parseModule summary >>= typecheckModule)
      _ -> liftIO (fail "checked value import fixture lacks its consumer")
  putStrLn "checked value imports: HPT parity, delayed injection and wrong-input refusal passed"

writeGenuineEmptyScopeFields :: FilePath -> IO [Term]
writeGenuineEmptyScopeFields work = do
  path <- writeGenuineEmptyMetadataScope work
  _ <- readExactScope path >>= either fail pure
  bytes <- BS.readFile path
  either (fail . show) (pure . snd)
    (deserialiseFromBytes decodeTerm (BSL.fromStrict bytes)) >>= \case
      TList values -> pure values
      _ -> fail "genuine exact scope has another envelope layout"

-- Purpose variants enter through the real request decoder. The base envelope
-- keeps its production-issued interface/native certificates and graph custody.
readScopeVariant :: ExactScope -> ([Term] -> [Term]) -> IO (Either String ExactScope)
readScopeVariant original change = do
  bytes <- BS.readFile (scopeManifestPath original)
  fields <- either (fail . show) (pure . snd)
    (deserialiseFromBytes decodeTerm (BSL.fromStrict bytes)) >>= \case
      TList values -> pure values
      _ -> fail "genuine exact scope has another envelope layout"
  (path,handle) <- openBinaryTempFile (takeDirectory (scopeManifestPath original)) "scope-variant.cbor"
  BS.hPut handle (toStrictByteString (encodeTerm (TList (change fields))))
  hClose handle
  readExactScope path

data InspectionScopeMode = RetainedInspection | CurrentSourceReload

admitInspectionScope :: ExactScope -> [FilePath] -> [ExactIfaceArtifact] -> IO ExactScope
admitInspectionScope = admitInspectionScopeWith RetainedInspection

admitReloadInspectionScope :: ExactScope -> [FilePath] -> [ExactIfaceArtifact] -> IO ExactScope
admitReloadInspectionScope = admitInspectionScopeWith CurrentSourceReload

admitInspectionScopeWith :: InspectionScopeMode -> ExactScope -> [FilePath] -> [ExactIfaceArtifact] -> IO ExactScope
admitInspectionScopeWith mode original paths values = do
  authorizationPath <- writeInspectionPurposeCodecFixture
    (takeDirectory (scopeManifestPath original)) paths values
  authorization <- readCodecTerm authorizationPath
  purpose <- case (mode,authorization) of
    (RetainedInspection,_) -> pure authorization
    (CurrentSourceReload,TList (TString "inspection1":fields)) ->
      pure (TList (TString "reload-inspection1":fields))
    _ -> fail "inspection fixture has another purpose layout"
  readScopeVariant original (\fields -> take 8 fields ++ [purpose] ++ drop 9 fields) >>= either fail pure

-- These rows come from mkBoundBinders' real checked interface/package outputs.
-- A purpose's interface inventory alone grants only TYPE selection.
admitCheckedInspectionScope :: ExactScope -> [FilePath] -> [ExactIfaceArtifact] -> IO ExactScope
admitCheckedInspectionScope original paths values = do
  scope <- admitInspectionScope original paths values
  rows <- forM values $ \artifact -> do
    let packages = exactPath artifact ++ ".packages"
    bytes <- BS.readFile packages
    pure ((artifact,packages,digest bytes),CheckedValueEvidence)
  admitted <- extendExactScopeGeneration scope rows [] >>= either fail pure
  unless (all (\artifact -> Map.lookup (exactUnit artifact,exactModule artifact)
      (scopeInterfaceEvidence admitted) == Just CheckedValueEvidence) values) $
    fail "checked fixture lost its actual checked-value role"
  pure admitted

exactScopeBinders :: IO ()
exactScopeBinders = withScratch $ \work -> do
  fields <- writeGenuineEmptyScopeFields work
  let path = work </> "binder-scope.cbor"
      text = TString . T.pack
      sha = text (replicate 64 '0')
      binder namespace occurrence parent = SymbolIdentity "main" "BinderFixture" namespace occurrence parent
      identity value = TList [TString (symbolUnit value), TString (symbolModule value)
        , TString (symbolNamespace value), TString (symbolOccurrence value)
        , maybe TNull TString (symbolRecordParent value)]
      -- Native selections accept ordinals, so request-supplied binder
      -- outlines must fail at that field before owner promotion.
      term groups = TList [if index == 6 then
          TList [TList [text "main", text "BinderFixture", sha, sha, sha, text (work </> "original.tpmod")
            , TList [TList [TInt ordinal, TList (map identity values), TList []]
              | (ordinal, values) <- zip [0..] groups]
            , TList [text (work </> "original.native-cert.cbor"),sha]
            , TList [text "full-carrier"], text "compiler-original", TBytes (BS.replicate 32 0)]]
        else field | (index,field) <- zip [0::Int ..] fields]
      readGroups groups = do
        BS.writeFile path (toStrictByteString (encodeTerm (term groups)))
        readExactScope path
      refused groups = do
        result <- readGroups groups
        case result of
          Left reason -> do
            putStrLn ("native binder ordinal refusal: " ++ reason)
            unless ("\"expected word\"" `isInfixOf` reason) $
              fail ("native binder outline did not reach ordinal refusal: " ++ reason)
          Right _ -> fail "native binder outline was accepted as native ordinals"
      answer = binder "value" "answer" Nothing
      sameSpelling = [answer, binder "type" "answer" Nothing
        , binder "value" "answer" (Just "RecordA"), binder "value" "answer" (Just "RecordB")]
      allFields = sameSpelling ++ [answer { symbolUnit = "another-unit" }
        , answer { symbolModule = "AnotherModule" }
        , binder "value" "anotherOccurrence" Nothing]
      large = [binder "value" (T.pack ("binder" ++ show index)) Nothing | index <- [1..6037 :: Int]]
  unless (and [(left == right) == (compare left right == EQ) | left <- allFields, right <- allFields]) $
    fail "SymbolIdentity Eq and Ord disagree"
  refused [[answer, answer]]
  refused [take 2 sameSpelling, drop 2 sameSpelling ++ [answer]]
  refused [large, [binder "value" "binder1" Nothing]]

checkedValueTypeClosure :: FilePath -> IO ()
checkedValueTypeClosure effects = withScratch $ \work -> do
  includes <- traverse canonicalizePath [work,"lib",effects]
  let producerPath = work </> "MetadataBashTarget.hs"
      consumerPath = work </> "CheckedCommandConsumer.hs"
  copyFile "test-source-boot/fixtures/MetadataBashTarget.hs" producerPath
  copyFile "test-source-boot/fixtures/CheckedCommandConsumer.hs" consumerPath
  prepared <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty CertifyHomeProductsCompile
    Nothing producerPath includes Nothing
  let result = pprPipelineResult prepared
      environment = prHscEnv result
  binders <- mkBoundBinders ["cmd"] 7 work result
  valueOwner <- maybe (fail "checked command has no canonical value owner") pure
    (parseValModule "Tidepool.Session.Val.G7")
  let valuePath = sessionHiPath work valueOwner
  valueBytes <- BS.readFile valuePath
  requirementBytes <- BS.readFile (valuePath ++ ".requirements")
  requirements <- case deserialiseFromBytes decodeTerm (BSL.fromStrict requirementBytes) of
    Right (remaining,TList rows) | BSL.null remaining -> forM rows $ \case
      TList [TString unit,TString name] -> pure (T.unpack unit,T.unpack name)
      _ -> fail "checked command type requirement has another format"
    _ -> fail "checked command type requirements cannot be decoded"
  unless (("main","Tidepool.Command.Types") `elem` requirements) $
    fail "checked Command fixture lacks its real home type dependency"
  let ownerNames = map moduleNameString (Map.keys (pprProductInterfaces prepared))
  preparedFixture <- capturePreparedFixture work prepared
  scopePath <- writeGenuineCandidateLexicalScope [] ownerNames work preparedFixture
  base <- readExactScope scopePath >>= either fail pure
  let originals = scopeInterfaces base
      value = ExactIfaceArtifact "main" "Tidepool.Session.Val.G7" valuePath (digest valueBytes) requirements
  let scope = emptySessionScope { ssRoot = work, ssExactScope = Just scopePath, ssValIfaces = [valueOwner] }
  isolated <- readCheckedValueImportAuthority environment [value]
  unless (case isolated of Left "incomplete exact interface dependency closure" -> True; _ -> False) $
    fail "a checked value authorized its absent type owner"
  verified <- readVerifiedExactIfaceClosureWithCheckedValues environment
    [iface | (iface,_,_) <- originals] [value] >>= either fail pure
  _ <- either fail pure (checkedValueImportAuthorityFromVerified verified [value])
  _ <- either fail pure (selectVerifiedExactInterfaces verified [value])
  forM_ [value {exactRequirements=[]},value {exactSha256=replicate 64 '0'}] $ \changed ->
    unless (case selectVerifiedExactInterfaces verified [changed] of Left _ -> True; Right _ -> False) $
      fail "late checked value weakened or changed its captured type proof"
  let missing = [iface | (iface,_,_) <- originals, exactModule iface /= "Tidepool.Command.Types"]
  refused <- readVerifiedExactIfaceClosureWithCheckedValues environment missing [value]
  unless (case refused of Left _ -> True; Right _ -> False) $
    fail "a checked command accepted an absent captured type owner"
  let aliasPath = work </> "captured-command-copy.hi"
      alias = value {exactPath=aliasPath}
  copyFile valuePath aliasPath
  copyFile (valuePath ++ ".packages") (aliasPath ++ ".packages")
  aliasClosure <- readVerifiedExactIfaceClosureWithCheckedValues environment
    [iface | (iface,_,_) <- originals] [alias] >>= either fail pure
  selected <- either fail pure (selectVerifiedValueInterfaces aliasClosure [alias])
  aliasInputs <- either throwIO pure (selectCapturedInterfaceInputs aliasClosure
    ([iface | (iface,_,_) <- originals] ++ [alias]))
  rawOwner <- hydrateInterfaceInputs environment aliasInputs
  unless (case hydratedClosureAsCapturedInputs (hydratedExactInputs rawOwner) of
      Left InterfaceUnownedThinHome{} -> True; _ -> False) $
    fail "raw thin TYPE selection acquired a completed checked owner"
  refusedThin <- try (void (retainInstalledInterfaceInputs
    (hydratedExactEnvironment rawOwner) (hydratedExactInputs rawOwner))) :: IO (Either InterfaceInputFailure ())
  unless (refusedThin == Left (InterfaceUnownedThinHome (exactUnit alias,exactModule alias))) $
    fail "completed retention accepted an unowned thin TYPE row"
  checkedAlias <- admitCheckedInspectionScope base includes [alias]
  ownedClosure <- readScopedInterfaceClosure environment checkedAlias
    [iface | (iface,_,_) <- scopeInterfaces checkedAlias] (scopeValueInterfaces checkedAlias) >>= either fail pure
  ownedInputs <- either throwIO pure (selectCapturedInterfaceInputs ownedClosure
    ([iface | (iface,_,_) <- originals] ++ [alias]))
  aliasOwner <- hydrateInterfaceInputs environment ownedInputs
  _ <- either throwIO pure (hydratedClosureAsCapturedInputs (hydratedExactInputs aliasOwner))
  let symbol = SymbolIdentity "main" "Tidepool.Session.Val.G7" "value" "cmd" Nothing
      requestedAlias = ("renamedCmd",symbol,alias)
  liveAliases <- hydrateCompletedValueAliases [requestedAlias] aliasOwner >>= either fail pure
  unless (fmap (renderType . idType) (Map.lookup "renamedCmd" (completedValueAliasIds liveAliases)) == Just "Command") $
    fail "current World alias lost its captured home-dependent value type"
  forM_ [[requestedAlias,requestedAlias]
    ,[("renamedCmd",symbol {symbolOccurrence="absent"},alias)]
    ,[("renamedCmd",symbol,alias {exactSha256=replicate 64 '0'})]] $ \wrong -> do
      refusedAlias <- hydrateCompletedValueAliases wrong aliasOwner
      unless (case refusedAlias of Left _ -> True; Right _ -> False) $
        fail "current World alias admitted duplicate winners, wrong native identity or changed captured bytes"
  unless (map (exactRequirements . fst) selected == [requirements]) $
    fail "captured value alias lost its complete original type requirements"
  forM_ [alias {exactSha256=replicate 64 '0'},alias {exactPath=aliasPath ++ ".missing"}] $ \wrong -> do
    rejected <- readVerifiedExactIfaceClosureWithCheckedValues environment
      [iface | (iface,_,_) <- originals] [wrong]
    unless (case rejected of Left _ -> True; Right _ -> False) $
      fail "captured command alias authorized changed or missing bytes"
  unless (length binders == 1) (fail "checked command has another binder inventory")
  laterBinders <- mkBoundBinders ["cmd"] 8 work result
  unless (length laterBinders == 1) (fail "second checked command has another binder inventory")
  laterOwner <- maybe (fail "second checked command has no canonical value owner") pure
    (parseValModule "Tidepool.Session.Val.G8")
  let laterPath = sessionHiPath work laterOwner
  laterBytes <- BS.readFile laterPath
  laterRequirements <- BS.readFile (laterPath ++ ".requirements")
  unless (laterRequirements == requirementBytes)
    (fail "same checked command type changed its captured requirements")
  let laterValue = value {exactModule="Tidepool.Session.Val.G8",exactPath=laterPath,exactSha256=digest laterBytes}
      interfaceIdentity artifact = (exactUnit artifact,exactModule artifact,exactPath artifact,exactSha256 artifact)
  forM_ [[],[value],[laterValue,value]] $ \values -> do
    accepted <- admitCheckedInspectionScope base includes values
    unless (map interfaceIdentity (scopeValueInterfaces accepted) == map interfaceIdentity values)
      (fail "inspection fixture changed its ordered captured value inventory")
  duplicatePurpose <- writeInspectionPurposeCodecFixture work includes [value,value] >>= readCodecTerm
  duplicateScope <- readScopeVariant base (\fields -> take 8 fields ++ [duplicatePurpose] ++ drop 9 fields)
  unless (case duplicateScope of
      Left diagnostic -> "duplicate checked value interface owners" `isInfixOf` diagnostic
      Right _ -> False)
    (fail "inspection fixture deduplicated or admitted duplicate captured value owners")
  consumerSource <- T.unpack . TE.decodeUtf8 <$> BS.readFile consumerPath
  inferredSource <- either fail pure
    (replaceTemplateMarker "import Tidepool.Command.Types (Command)\n" "" consumerSource
      >>= replaceTemplateMarker "__result :: Command\n" "")
  let receiptDirectory = work </> ".exact-compilations"
      receipts = doesDirectoryExist receiptDirectory >>= \exists ->
        if exists then listDirectory receiptDirectory else pure []
  withResidentPipelineSelected includes $ \compile ->
    forM_ [(True,consumerSource),(False,inferredSource)] $ \(explicitType,source) -> do
        writeFile consumerPath source
        capture <- admitCheckedInspectionScope base includes [value]
        before <- receipts
        checked <- compile CheckedEnvironment Set.empty (ExactScopeCompile GeneralCompile capture)
          (Just scope {ssExactScope=Just (scopeManifestPath capture)}) consumerPath includes Nothing
        unless (fmap renderType (crResultType checked) == Just "Command") $
          fail "dependency-ordered command value injection changed its captured type"
        -- Force actual retained bodies after the checked Session phase, including
        -- a constructor representation reached through the dependent unfolding.
        -- Printing an Id or comparing its Name does not force this lazy knot.
        commandHome <- maybe (fail "checked phase lost Command TYPE home") pure
          (lookupHpt (hsc_HPT (crHscEnv checked)) (mkModuleName "Tidepool.Command.Types"))
        command <- case [identifier | identifier <- typeEnvIds (md_types (hm_details commandHome))
            , getOccString identifier == "bashCommand"] of
          [identifier] -> pure identifier
          _ -> fail "checked phase lost bashCommand's captured Id"
        let inspect seen [] = pure seen
            inspect seen (identifier:pending)
              | idName identifier `Set.member` seen = inspect seen pending
              | otherwise = do
                  let reached = Set.insert (idName identifier) seen
                  case isDataConWorkId_maybe identifier of
                    Just constructor | getOccString constructor == "CommandSpec" -> do
                      unless (length (DC.dataConOrigArgTys constructor) == 6) $
                        fail "dependent command unfolding retained an abstract or stale CommandSpec"
                      inspect reached pending
                    _ -> case maybeUnfoldingTemplate (realIdUnfolding identifier) of
                      Nothing -> inspect reached pending
                      Just body -> inspect reached
                        ([dependency | dependency <- exprSomeFreeVarsList isId body
                          , Just owner <- [nameModule_maybe (idName dependency)]
                          , moduleUnit owner == stringToUnit "main"] ++ pending)
        reached <- inspect Set.empty [command]
        unless (any (\name -> getOccString name == "CommandSpec"
            && fmap (moduleNameString . moduleName) (nameModule_maybe name) == Just "Tidepool.Effects.Core")
            (Set.toList reached)) $
          fail "checked phase did not force the dependent command constructor unfolding"
        after <- receipts
        receiptPath <- case Set.toList (Set.fromList after `Set.difference` Set.fromList before) of
          [directory] -> pure (receiptDirectory </> directory </> "receipt.cbor")
          _ -> fail "checked command did not publish exactly one completion receipt"
        receiptBytes <- BS.readFile receiptPath
        (exactRows,roles) <- case deserialiseFromBytes decodeTerm (BSL.fromStrict receiptBytes) of
          Right (remaining,TList [TString "TPEXACTCOMPILE",TString "4",_,_,_,_,_,_,TList rows,_,TList homeRoles])
            | BSL.null remaining -> pure (rows,homeRoles)
          _ -> fail "checked command completion receipt has another layout"
        let expectedEdge = TList [TString "none",TString "Tidepool.Command.Types",TBool False,TString "main"]
            expectedRole = TList [TString "none",TString "Tidepool.Command.Types",TBool False,TString "main",TInt 1]
        rootEdges <- case [edges
            | TList [TString "main",TString "CheckedCommandConsumer",TBool False,TList edges] <- exactRows] of
          [edges] -> pure edges
          _ -> fail "checked command completion did not retain exactly one root SOURCE row"
        unless (rootEdges == [expectedEdge | explicitType]
            && roles == [expectedRole | explicitType]) $
          fail ("checked value completion confused SOURCE imports with retained TYPE custody: "
            ++ show (explicitType,rootEdges,roles))
  putStrLn "checked command value: SOURCE/type distinction, complete type closure, delayed injection and missing/changed-owner refusal passed"

-- Direct source imports have set semantics. Their fresh/retained provenance and
-- authored order must not change the row installed for a completed original.
canonicalMixedSourceAdjacency :: IO ()
canonicalMixedSourceAdjacency = withScratch $ \work -> do
  let leaves = ["CanonicalMixedA","CanonicalMixedB","CanonicalMixedZ"]
      support = ("main","CanonicalMixedSupport")
      expected = [("main",name) | name <- leaves]
      originalRoot = work </> "original"
      target = work </> "CanonicalMixedConsumer.hs"
      includes = [work]
  createDirectory originalRoot
  forM_ (leaves ++ [snd support,"CanonicalMixedConsumer"]) $ \name ->
    forM_ [work,originalRoot] $ \root ->
      copyFile ("test-source-boot/fixtures" </> name <.> "hs") (root </> name <.> "hs")
  original <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty CertifyHomeProductsCompile
    Nothing (originalRoot </> "CanonicalMixedConsumer.hs") [originalRoot] Nothing
  fixture <- capturePreparedFixture originalRoot original
  let purpose = GeneralCompile
  withResidentPipelineSelected includes $ \compile ->
    forM_ [0::Int .. 7] $ \mask' -> forM_ [False,True] $ \reversed -> do
      let history = work </> (show mask' ++ "-" ++ show reversed)
          retained = [name | (index,name) <- zip [0..] leaves, testBit mask' index]
          authored = if reversed then reverse leaves else leaves
      createDirectory history
      writeFile (work </> snd support <.> "hs") (unlines
        (["module CanonicalMixedSupport (Answer) where"]
          ++ ["import " ++ name ++ " (" ++ [last name] ++ ")" | name <- authored]
          ++ ["type Answer = (A, B, Z)"]))
      scopePath <- if null retained then writeGenuineEmptyMetadataScope history
        else writeGenuineMetadataScope history retained fixture
      base <- readExactScope scopePath >>= either fail pure
      inspection <- admitInspectionScope base includes []
      let lexicalRows = [(("main",name),[]) | name <- retained]
      admitted <- extendExactScopeGeneration inspection [] lexicalRows >>= either fail pure
      unless (Map.fromList (scopeLexical admitted) == Map.fromList lexicalRows
          && Set.null (scopeSourceSelectedOwners admitted)) $
        fail "mixed source fixture lost its retained lexical/source-selection partition"
      let session = emptySessionScope {ssRoot=work,ssExactScope=Just (scopeManifestPath admitted)}
      prepared <- compile (PreparedProducts Nothing) Set.empty (ExactScopeCompile purpose admitted)
        (Just session) target includes Nothing
      requirements <- either fail pure (preparedHomeRequirements prepared (fst support) (snd support))
      unless (requirements == expected) $
        fail ("mixed source provenance changed canonical adjacency: " ++ show (retained,authored,requirements))
      let captureDirectory = history </> "capture"
      createDirectory captureDirectory
      originals <- newOriginalInterfaceArtifacts (prHscEnv (pprPipelineResult prepared))
        (pprFinalizedModules prepared) (retainedOriginalInterfaces prepared) captureDirectory
      certified <- writeCertifiedProductsKeeping includes originals captureDirectory prepared Nothing []
      let proofs = certifiedSourceOriginals certified
          admissions = finalizedLocalAdmissions (certifiedFinalizedArtifacts certified)
          expectedFresh = Set.fromList (support : [("main",name) | name <- leaves, name `notElem` retained])
      unless (Map.keysSet proofs == expectedFresh) $
        fail ("mixed source capture differs from its actual fresh owners: " ++ show (Map.keys proofs,expectedFresh))
      rows <- forM (Map.toAscList proofs) $ \(key,proof) -> do
        capture <- maybe (fail "mixed source original lacks finalized interface custody") pure
          (Map.lookup key admissions)
        imports <- either fail pure (preparedHomeRequirements prepared (fst key) (snd key))
        pure (key,localFinalizedInterface capture,proof,imports)
      inherited <- either fail pure (extendSourceSelectedOriginals
        (preparedExactCompilation prepared >>= compilationSourceSelection) admitted)
      captured <- extendExactScopeGeneration inherited
        [(row,ModuleInterfaceEvidence proof) | (_,row,proof,_) <- rows]
        [(key,imports) | (key,_,_,imports) <- rows] >>= either fail pure
      reused <- compile (PreparedProducts Nothing) Set.empty (ExactScopeCompile purpose captured)
        (Just session) target includes Nothing
      unless (isNothing (preparedExactCompilation reused >>= compilationSourceSelection)) $
        fail "ordinary retained lexical imports unexpectedly demanded current source"
      -- Reload inspection deliberately requalifies the current source graph.
      -- Reapply real owner extensions after reading its distinct purpose.
      reloadBase <- admitReloadInspectionScope base includes []
      reloadLexical <- extendExactScopeGeneration reloadBase [] lexicalRows >>= either fail pure
      reloadInherited <- either fail pure (extendSourceSelectedOriginals
        (preparedExactCompilation prepared >>= compilationSourceSelection) reloadLexical)
      reload <- extendExactScopeGeneration reloadInherited
        [(row,ModuleInterfaceEvidence proof) | (_,row,proof,_) <- rows]
        [(key,imports) | (key,_,_,imports) <- rows] >>= either fail pure
      unless (Map.fromList (scopeLexical reload) == Map.fromList (scopeLexical captured)) $
        fail "mixed source reload changed its captured lexical graph"
      rechecked <- compile (PreparedProducts Nothing) Set.empty (ExactScopeCompile purpose reload)
        (Just session {ssExactScope=Just (scopeManifestPath reload)}) target includes Nothing
      selected <- maybe (fail "mixed source history omitted its current original proof") pure
        (preparedExactCompilation rechecked >>= compilationSourceSelection)
      either fail (const (pure ())) (extendSourceSelectedOriginals (Just selected) reload)
      let evidence = selectedOriginalEvidence selected
          change key edit = selected {selectedOriginalEvidence=evidence
            {dependencyModules=[if (dependencyModuleUnit node,dependencyModuleName node) == key
                then node {dependencyModuleImports=edit (dependencyModuleImports node)} else node
              | node <- dependencyModules evidence]}}
          missing = change support (filter ((/= head leaves) . dependencyImportName))
          extra = change ("main",last leaves)
            (DependencyImport DependencyUnqualified (head leaves) False (Just (work </> head leaves <.> "hs")) :)
          permuted = selected {selectedOriginalEvidence=evidence
            {dependencyModules=[node {dependencyModuleImports=reverse (dependencyModuleImports node)}
              | node <- reverse (dependencyModules evidence)]}}
      either fail (const (pure ())) (extendSourceSelectedOriginals (Just permuted) reload)
      forM_ [missing,extra] $ \mutated ->
        unless (either (const True) (const False) (extendSourceSelectedOriginals (Just mutated) reload)) $
          fail "mixed source graph admitted a missing or extra inherited identity"
  putStrLn "mixed source adjacency: 16 fresh/retained partitions and import permutations, inherited rechecks and identity refusals"

canonicalCurrentSource :: IO ()
canonicalCurrentSource = withTiming $ withScratch $ \work -> do
  forM_ ["CanonicalSource.hs","CanonicalDependency.hs","CanonicalConsumer.hs"] $ \name ->
    copyFile ("test-source-boot/fixtures" </> name) (work </> name)
  let owner = work </> "CanonicalSource.hs"
      consumer = work </> "CanonicalConsumer.hs"
      includes = [work]
  original <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty CertifyHomeProductsCompile
    Nothing owner includes Nothing
  originalFixture <- capturePreparedFixture work original
  scopePath <- writeGenuineMetadataScope work ["CanonicalSource","CanonicalDependency"] originalFixture
  (base,admissionDiagnostics) <- captureDiagnostics (readExactScope scopePath >>= either fail pure)
  unless (counterTotal "exact_scope.certificate_decodes" admissionDiagnostics
        == fromIntegral (Map.size (scopeModuleInterfaceProofs base))) $
    fail "canonical scope did not decode each admitted certificate once"
  forM_ [1::Int .. 3] $ \_ -> do
    (verdict,diagnostics) <- captureDiagnostics (revalidateExactScope (prHscEnv (pprPipelineResult original)) base)
    either fail pure verdict
    unless (counterTotal "exact_scope.certificate_decodes" diagnostics == 0
        && counterTotal "package_proof.sidecar_decodes" diagnostics == 0
        && counterTotal "package_proof.union_extensions" diagnostics == 0
        && counterTotal "package_proof.authenticated_sidecars" diagnostics
          == fromIntegral (length (scopeInterfaces base))) $
      fail "current proof redecoded admitted facts or skipped sidecar authentication"
  let batchDirectory = work </> "scope-input-batch"
      originalInputs = [(row,ModuleInterfaceEvidence proof) | row <- scopeInterfaces base
        , let (iface,_,_) = row
        , Just proof <- [Map.lookup (exactUnit iface,exactModule iface) (scopeModuleInterfaceProofs base)]]
  createDirectory batchDirectory
  emptyPath <- writeGenuineEmptyMetadataScope batchDirectory
  empty <- readExactScope emptyPath >>= either fail pure
  nonTopological <- extendExactScopeInputs empty (reverse originalInputs) >>= either fail pure
  unless (scopeInterfaces nonTopological == reverse (scopeInterfaces base)) $
    fail "batched canonical input extension changed offered row order"
  dependent <- case [(row,evidence) | (row@(iface,_,_),evidence) <- originalInputs
      , not (null (exactRequirements iface))] of
    value:_ -> pure value
    [] -> fail "canonical input fixture lacks its real cross-owner dependency"
  missingClosure <- extendExactScopeInputs empty [dependent]
  unless (either (const True) (const False) missingClosure) $
    fail "canonical input extension admitted an incomplete required owner closure"
  unless (null (scopeProducts base) && null (scopeExecutionOwners base) && null (scopeExecutionGraphs base)) $
    fail "canonical current-source fixture unexpectedly retained native execution authority"
  admitted <- admitInspectionScope base includes []
  let session = emptySessionScope {ssRoot=work,ssExactScope=Just (scopeManifestPath admitted)}
      check compile purpose = compile CheckedEnvironment Set.empty (ExactScopeCompile purpose admitted)
        (Just session) consumer includes Nothing
  let purpose = GeneralCompile
  originalBytes <- BS.readFile owner
  dependencyBytes <- BS.readFile (work </> "CanonicalDependency.hs")
  withResidentPipelineSelected includes $ \compile -> do
    -- An ordinary request admits the worker's default search roots. Its
    -- unchanged summaries must not supply that broader search order to the
    -- next exact request, whose source selection owns only sealed roots.
    warm <- compile CheckedEnvironment Set.empty GeneralCompile Nothing consumer includes Nothing
    unless (any ((/= includes) . importPaths . ms_hspp_opts)
        [summary | ModuleNode _ summary <- mgModSummaries'
          (hsc_mod_graph (crHscEnv warm))]) $
      fail "ordinary-to-exact control lacks historical broader summary roots"
    (_,sourceDiagnostics) <- captureDiagnostics (check compile purpose)
    -- Both canonical dependencies implicitly import the same Prelude.
    unless (counterTotal "package_preflight.root_requests" sourceDiagnostics == 2
        && counterTotal "package_preflight.physical_reads" sourceDiagnostics == 1)
      (fail "canonical package admission must resolve both imports and read Prelude once")
    receipts <- listDirectory (work </> ".exact-compilations")
    let receiptPath = work </> ".exact-compilations" </> head receipts </> "receipt.cbor"
    receiptFacts <- readReceiptCodecFacts work receiptPath
    unless (Set.fromList (codecReceiptSourceSelected receiptFacts)
        == Set.fromList [("main","CanonicalSource"),("main","CanonicalDependency")]) $
      fail "canonical source receipt lost its typed transitive source-selected closure"
    let emptyRoot = work </> "empty-search-root"
    createDirectory emptyRoot
    -- Generate the nearby search-order/product-role combinations. Current
    -- Finder selection is the oracle: the empty root supplies no provider,
    -- and both operations must retain the same original type-only closure.
    forM_ [[emptyRoot,work],[work,emptyRoot],[work,work]] $ \search -> do
      currentScope <- admitInspectionScope base search (scopeValueInterfaces admitted)
      let checkCurrent = do
            previousReceipts <- listDirectory (work </> ".exact-compilations")
            _ <- compile CheckedEnvironment Set.empty (ExactScopeCompile purpose currentScope)
              (Just session {ssExactScope=Just (scopeManifestPath currentScope)}) consumer search Nothing
            currentReceipts <- listDirectory (work </> ".exact-compilations")
            currentReceipt <- case filter (`notElem` previousReceipts) currentReceipts of
              [entry] -> pure (work </> ".exact-compilations" </> entry </> "receipt.cbor")
              _ -> fail "checking transition did not issue one exact source receipt"
            codecReceiptSourceSelected <$> readReceiptCodecFacts work currentReceipt
          prepareCurrent = do
            selected <- compile (PreparedProducts Nothing) Set.empty (ExactScopeCompile purpose currentScope)
              (Just session {ssExactScope=Just (scopeManifestPath currentScope)}) consumer search Nothing
            currentCompilation <- maybe (fail "search transition omitted exact compilation") pure
              (preparedExactCompilation selected)
            unless (null (scopeProducts (compilationScope currentCompilation))
                && null (scopeExecutionGraphs (compilationScope currentCompilation))) $
              fail "source selection granted execution custody to canonical type-only originals"
            currentSelection <- maybe (fail "preparation transition omitted current source proof") pure
              (compilationSourceSelection currentCompilation)
            pure [key | (key,_,_,_) <- selectedOriginalRows currentSelection]
      forM_ [checkCurrent,prepareCurrent] $ \selectCurrent -> do
        _ <- compile CheckedEnvironment Set.empty GeneralCompile Nothing consumer search Nothing
        currentOwners <- selectCurrent
        unless (Set.fromList currentOwners
            == Set.fromList [("main","CanonicalSource"),("main","CanonicalDependency")]) $
          fail "search/product-role transition changed the canonical source closure"
    _ <- check compile purpose
    copyFile "test-source-boot/fixtures/CanonicalDependencyChanged.hs" (work </> "CanonicalDependency.hs")
    requireOriginalSourceBytesChanged "canonical current-source admitted dependency"
      ("main","CanonicalDependency") (work </> "CanonicalDependency.hs") (digest dependencyBytes)
      (check compile purpose)
    BS.writeFile (work </> "CanonicalDependency.hs") dependencyBytes
    _ <- check compile purpose
    BS.writeFile owner "module CanonicalSource where\ntype Answer = Bool\n"
    requireOriginalSourceBytesChanged "canonical current-source drift"
      ("main","CanonicalSource") owner (digest originalBytes) (check compile purpose)
    removeFile owner
    requireOriginalSourceRejection "canonical current-source missing original"
      (ExecutionSourceUnavailable ("main","CanonicalSource")) (check compile purpose)
    BS.writeFile owner originalBytes
    _ <- check compile purpose
    pure ()
  putStrLn "canonical current source: captured and persisted interface-only proofs, exact imports, duplicate imports, dependency/source drift and missing refusal"

canonicalSourceObligations :: IO ()
canonicalSourceObligations = withTiming $ withScratch $ \work -> do
  forM_ ["CanonicalUnusedSource.hs","CanonicalUnusedDependency.hs","CanonicalUnusedConsumer.hs"] $ \name ->
    copyFile ("test-source-boot/fixtures" </> name) (work </> name)
  let owner = work </> "CanonicalUnusedSource.hs"
      dependency = work </> "CanonicalUnusedDependency.hs"
      consumer = work </> "CanonicalUnusedConsumer.hs"
      includes = [work]
      ownerName = mkModuleName "CanonicalUnusedSource"
      dependencyKey = ("main","CanonicalUnusedDependency")
  original <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty CertifyHomeProductsCompile
    Nothing owner includes Nothing
  finalized <- maybe (fail "unused import fixture lacks its original finalized owner") pure
    (Map.lookup ownerName (pprFinalizedModules original))
  let environment = prHscEnv (pprPipelineResult original)
      usageOwners = homeInterfaceUsageOwners environment (hm_iface (finalizedHomeModInfo finalized))
      required = dependencyKey `elem` usageOwners
      retained = "CanonicalUnusedSource" : ["CanonicalUnusedDependency" | required]
      imported = [edge | node <- dependencyModules (preparedFreshDependencies original)
        , dependencyModuleName node == "CanonicalUnusedSource", edge <- dependencyModuleImports node
        , dependencyImportName edge == "CanonicalUnusedDependency"]
  unless (length imported == 1 && all ((== Just dependency) . dependencyImportSelected) imported) $
    fail "unused import fixture lacks its genuine parsed home edge"
  originalFixture <- capturePreparedFixture work original
  scopePath <- writeGenuineMetadataScope work retained originalFixture
  base <- readExactScope scopePath >>= either fail pure
  ownerProof <- maybe (fail "unused import fixture lacks canonical custody") pure
    (Map.lookup ("main","CanonicalUnusedSource") (scopeModuleInterfaceProofs base))
  unless (Map.keys (canonicalRequirements ownerProof) == usageOwners
      && Map.member dependencyKey (scopeModuleInterfaceProofs base) == required
      && null (scopeProducts base) && null (scopeExecutionGraphs base)) $
    fail "unused import scope invented an interface or native obligation"
  admitted <- admitInspectionScope base includes []
  let purpose = GeneralCompile
      session = emptySessionScope {ssRoot=work,ssExactScope=Just (scopeManifestPath admitted)}
      check compile = compile CheckedEnvironment Set.empty (ExactScopeCompile purpose admitted)
        (Just session) consumer includes Nothing
  originalBytes <- BS.readFile dependency
  withResidentPipelineSelected includes $ \compile -> do
    _ <- check compile
    copyFile "test-source-boot/fixtures/CanonicalUnusedDependencyChanged.hs" dependency
    if required
      then requireOriginalSourceBytesChanged "current source retained obligation"
        dependencyKey dependency (digest originalBytes) (check compile)
      else void (check compile)
    ordinary <- compile (PreparedProducts Nothing) Set.empty GeneralCompile
      Nothing consumer includes Nothing
    changedSource <- sourceEvidence dependency
    unless (Map.member (mkModuleName "CanonicalUnusedDependency") (pprFinalizedModules ordinary)
        && any (\source -> dependencySourcePath source == dependencySourcePath changedSource
          && dependencySourceSha256 source == dependencySourceSha256 changedSource)
          (dependencySources (preparedFreshDependencies ordinary))) $
      fail "ordinary fresh source refresh inherited an exact retained obligation"
    BS.writeFile dependency originalBytes
    void (check compile)
  putStrLn ("canonical source obligations: actual GHC usage=" ++ show required
    ++ ", ordinary fresh refresh accepted, source import shape preserved, " ++ if required
      then "held dependency drift refused and recovered"
      else "unretained dependency remained fresh after drift")

-- The current-source refusal must consume a genuinely parsed authored import;
-- an ordinary exact import reuses its already admitted lexical owner.
data AuthoredImportTemplate = NativeImportTemplate | CheckingImportTemplate

authoredCurrentImportPurpose :: AuthoredImportTemplate -> FilePath -> String -> String -> IO CompilePurpose
authoredCurrentImportPurpose kind target moduleName imported = do
  flags <- defaultParserDynFlags
  source <- readFile target
  template <- either fail pure (replaceTemplateMarker imported preambleImportMarker source)
  plan <- analyzeCellWithFlags flags template (imported ++ "\n") >>= either (fail . show) pure
  rendering <- either fail pure $ replaceImportRendering preambleImportMarker
    (appendImportRendering (locatedImportsRendering (prologueImports (cellPlanPrologue plan)))
      (literalImportRendering preambleImportMarker)) (literalImportRendering template)
  mapped <- either fail pure
    (captureProtectedTemplateImports flags template >>= renderProtectedTemplateImports 0)
  let buildRecipe = case kind of
        NativeImportTemplate -> generatedScaffoldRecipeWithImportRendering
        CheckingImportTemplate -> generatedCheckingTemplateRecipeWithImportRendering
  recipe <- buildRecipe flags (CheckedTemplateImports [] [])
    mapped template rendering target moduleName >>= either fail pure
  writeFile target (importRenderingSource rendering)
  pure (GeneratedScaffoldCompile recipe GeneralCompile)

-- A genuine compiler cohort contains both the original target's orphan and an
-- unrelated sibling. Interface presence and graph reachability cannot replace
-- the canonical target's original orphan visibility census.
activationPreviewOriginalOrphanScope :: IO ()
activationPreviewOriginalOrphanScope = withTiming $ withScratch $ \work -> do
  parserFlags <- defaultParserDynFlags
  let target = work </> "Expr.hs"
      originalTarget = ("main","ExecutionSealedQuoter")
      sibling = ("main","GeneratedScaffoldOrphanSibling")
  forM_ ["ExecutionClass.hs","ExecutionHiddenOrphan.hs","ExecutionSealedQuoter.hs"
    ,"GeneratedScaffoldOrphanSibling.hs","GeneratedScaffoldOrphanCapture.hs"] $ \name ->
    copyFile ("test-source-boot/fixtures" </> name) (work </> name)
  original <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty CertifyHomeProductsCompile
    Nothing (work </> "GeneratedScaffoldOrphanCapture.hs") [work] Nothing
  captured <- capturePreparedFixture work original
  let owners = filter (/= "GeneratedScaffoldOrphanCapture") (preparedNames original)
  scopePath <- writeGenuineExecutionScope owners owners work captured
  admitted <- readExactScope scopePath >>= either fail pure
  let graphFor selection = do
        let byOwner = Map.fromList [((exactUnit interface,exactModule interface),interface)
              | (interface,_,_) <- scopeInterfaces selection]
        forM (scopeLexical selection) $ \(owner,imports) -> do
          interface <- maybe (fail "original orphan control graph lacks its interface") pure
            (Map.lookup owner byOwner)
          pure (CheckedTemplateInterface (fst owner) (snd owner) (exactSha256 interface) imports)
  graph <- graphFor admitted
  consumed <- maybe (fail "original orphan control lacks its consumed imports") pure
    (lookup originalTarget (scopeLexical admitted))
  unless (all (`elem` map fst (scopeLexical admitted)) [sibling,("main","ExecutionClass")])
    (fail "original orphan control did not retain its genuine graph-present sibling")
  let environment = prHscEnv (pprPipelineResult original)
  root <- case lookupHpt (hsc_HPT environment) (mkModuleName (snd originalTarget)) of
    Just home -> pure (hm_iface home)
    Nothing -> fail "original orphan control lost its compiler target interface"
  let originalOrphans = [(unitString (moduleUnit owner),moduleNameString (moduleName owner))
        | owner <- dep_orphs (mi_deps root)]
  unless (("main","ExecutionHiddenOrphan") `elem` originalOrphans && sibling `notElem` originalOrphans)
    (fail "original canonical orphan census does not distinguish its unrelated sibling")
  protected <- readFile "test-source-boot/fixtures/GeneratedScaffoldOrphanExpr.hs"
  writeFile target protected
  let scope = emptySessionScope {ssRoot=work,ssExactScope=Just scopePath}
      recipe owner source = generatedActivationPreviewRecipe parserFlags graph (InterfacePreviewTarget owner) source source target "Expr"
        >>= either fail pure
      requireMissing label action = do
        refused <- sourceFailureDiagnostics action
        case refused of
          Left diagnostics | any (diagnosticAtPath target "No instance for") diagnostics -> pure ()
          Left diagnostics -> fail (label ++ " failed for another source reason: " ++ show diagnostics)
          Right _ -> fail (label ++ " acquired an orphan outside its original visibility")
  withResidentPipelineSelected [work] $ \compile -> do
    selected <- recipe originalTarget protected
    let purpose = GeneratedScaffoldCompile selected GeneralCompile
    accepted <- compile (PreparedProducts Nothing) Set.empty purpose (Just scope) target [] Nothing
    unless (hasPreparedIntResultLiteral 42 accepted)
      (fail "protected preview lost its genuine original orphan dictionary")
    let other = T.unpack (T.replace "c (0 :: Int)" "c True" (T.pack protected))
    writeFile target other
    siblingRecipe <- recipe originalTarget other
    requireMissing "graph-present sibling orphan" $
      compile CheckedEnvironment Set.empty (GeneratedScaffoldCompile siblingRecipe GeneralCompile)
        (Just scope) target [] Nothing
    ownOrphanRecipe <- recipe sibling other
    ownOrphan <- compile (PreparedProducts Nothing) Set.empty
      (GeneratedScaffoldCompile ownOrphanRecipe GeneralCompile) (Just scope) target [] Nothing
    unless (hasPreparedIntResultLiteral 99 ownOrphan)
      (fail "preview original target lost the orphan it defines itself")
    let ordinarySource = T.unpack (T.replace "fromInteger (c (0 :: Int))" "(0 :: Int)" (T.pack protected))
    unless (ordinarySource /= protected) (fail "ordinary import control retained its orphan instance demand")
    writeFile target ordinarySource
    ordinaryResult <- compile (PreparedProducts Nothing) Set.empty GeneralCompile (Just scope) target [] Nothing
    requireExactProviderImport "Expr" "ExecutionClass" ordinaryResult
    unless (maybe False (isNothing . compilationSourceSelection) (preparedExactCompilation ordinaryResult)) $
      fail "ordinary class import acquired a current-source selection"
    authoredPurpose <- authoredCurrentImportPurpose NativeImportTemplate target "Expr" "import ExecutionClass (C(..))"
    requireOriginalSourceRejection "authored import after scoped preview"
      (ExecutionSourceUnavailable ("main","ExecutionClass")) $
      compile CheckedEnvironment Set.empty authoredPurpose (Just scope) target [] Nothing
    writeFile target protected
    ordinary <- generatedScaffoldRecipe parserFlags
      (CheckedTemplateImports [("main","ExecutionClass")] graph)
      protected protected target "Expr" >>= either fail pure
    requireMissing "ordinary protected template after scoped preview" $
      compile CheckedEnvironment Set.empty (GeneratedScaffoldCompile ordinary GeneralCompile)
        (Just scope) target [] Nothing
    recovered <- compile (PreparedProducts Nothing) Set.empty purpose (Just scope) target [] Nothing
    unless (hasPreparedIntResultLiteral 42 recovered)
      (fail "preview orphan visibility did not recover after refusal")
    let privateOwners = filter (/= snd originalTarget) owners
    privatePath <- writeGenuineExecutionScope privateOwners privateOwners work captured
    privateScope <- readExactScope privatePath >>= either fail pure
    when (any (\(iface,_,_) -> exactModule iface == snd originalTarget) (scopeInterfaces privateScope))
      (fail "private preview control retained its generated interface")
    privateGraph <- graphFor privateScope
    source <- SHA.hash <$> BS.readFile (work </> "ExecutionSealedQuoter.hs")
    let families = [(unitString (moduleUnit owner),moduleNameString (moduleName owner))
          | owner <- dep_finsts (mi_deps root)]
        privateTarget = PrivatePreviewTarget originalTarget source consumed originalOrphans families
        privateSession = Just (scope { ssExactScope = Just privatePath })
        privateRecipe original body = generatedActivationPreviewRecipe parserFlags privateGraph original
          body body target "Expr" >>= either fail pure
    selectedPrivate <- privateRecipe privateTarget protected
    acceptedPrivate <- compile (PreparedProducts Nothing) Set.empty
      (GeneratedScaffoldCompile selectedPrivate GeneralCompile) privateSession target [] Nothing
    unless (hasPreparedIntResultLiteral 42 acceptedPrivate)
      (fail "private preview lost its original orphan dictionary")
    writeFile target other
    siblingPrivate <- privateRecipe privateTarget other
    requireMissing "private preview graph-present sibling orphan" $
      compile CheckedEnvironment Set.empty (GeneratedScaffoldCompile siblingPrivate GeneralCompile)
        privateSession target [] Nothing
    let rejectPrivate session proof reason = do
          forged <- privateRecipe proof other
          refused <- try (void (compile CheckedEnvironment Set.empty
            (GeneratedScaffoldCompile forged GeneralCompile) session target [] Nothing))
            :: IO (Either SomeException ())
          case refused of
            Left failure | reason `isInfixOf` show failure -> pure ()
            Left failure -> fail ("private preview refused for another reason: " ++ show failure)
            Right _ -> fail "private preview admitted an unrelated witness"
    rejectPrivate (Just scope) privateTarget "private target conflicts with a captured or current module"
    rejectPrivate privateSession (PrivatePreviewTarget originalTarget source consumed (sibling:originalOrphans) families)
      "HOME witness lacks a consumed interface"
    rejectPrivate privateSession (PrivatePreviewTarget originalTarget source consumed originalOrphans
      (("main","ExecutionHiddenOrphan"):families)) "HOME witness lacks a consumed interface"
    rejectPrivate privateSession (PrivatePreviewTarget originalTarget source consumed
      (("missing-test-unit","NotInstalled"):originalOrphans) families)
      "package witness is unavailable"
    writeFile target protected
    recoveredPrivate <- compile (PreparedProducts Nothing) Set.empty
      (GeneratedScaffoldCompile selectedPrivate GeneralCompile) privateSession target [] Nothing
    unless (hasPreparedIntResultLiteral 42 recoveredPrivate)
      (fail "private preview failed to recover after witness refusal")
  putStrLn "activation preview orphan scope: interface and private dictionaries, sibling and conflicting owner refusals, target-owned orphan, authored SOURCE refusal, ordinary template isolation, recovery"

ownedBindings :: Module -> String -> PreparedPipelineResult -> [(Core.CoreBndr,Core.CoreExpr)]
ownedBindings owner occurrence prepared =
  [(identifier,body) | bindings <- maybeToList (finalizedCoreBindings owner prepared)
    , (identifier,body) <- Core.flattenBinds bindings
    , nameModule_maybe (idName identifier) == Just owner
    , nameOccName (idName identifier) == mkVarOcc occurrence]

uniqueBinding :: String -> Module -> String -> PreparedPipelineResult -> IO (Core.CoreBndr,Core.CoreExpr)
uniqueBinding label owner occurrence prepared = case ownedBindings owner occurrence prepared of
  [binding] -> pure binding
  _ -> fail (label ++ ": expected one binding for " ++ occurrence)

boxedInt :: Integer -> Core.CoreExpr -> Bool
boxedInt expected = \case
  Core.App (Core.Var constructor) (Core.Lit (LitNumber LitNumInt value)) ->
    idName constructor == idName (dataConWorkId intDataCon) && value == expected
  _ -> False

generatedScaffoldImports :: IO ()
generatedScaffoldImports = withTiming $ withScratch $ \work -> do
  parserFlags <- defaultParserDynFlags
  let supportPath = work </> "GeneratedScaffoldHomeSupport.hs"
      capturePath = work </> "GeneratedScaffoldCapture.hs"
      target = work </> "Expr.hs"
      includes = [work]
      supportOwner = ("main","GeneratedScaffoldHomeSupport")
      requireHiddenSource label = requireOriginalSourceRejection label (ExecutionSourceUnavailable supportOwner)
      originalOwners = filter (/= "GeneratedScaffoldCapture") . preparedNames
  copyFile "test-source-boot/fixtures/GeneratedScaffoldHomeSupport.hs" supportPath
  copyFile "test-source-boot/fixtures/GeneratedScaffoldCapture.hs" capturePath
  copyFile "test-source-boot/fixtures/GeneratedScaffoldExpr.hs" target
  original <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty CertifyHomeProductsCompile
    Nothing capturePath includes Nothing
  originalFixture <- capturePreparedFixture work original
  hiddenPath <- writeGenuineCandidateNativeScope [] (originalOwners original) work originalFixture
  hidden <- readExactScope hiddenPath >>= either fail pure
  let supportModule = mkModule (stringToUnit (fst supportOwner)) (mkModuleName (snd supportOwner))
      answerIdentity = SymbolIdentity "main" "GeneratedScaffoldHomeSupport" "value" "answer" Nothing
      resultBinding label prepared = uniqueBinding label
        (tcg_mod (prTargetTcGblEnv (pprPipelineResult prepared))) "__result" prepared
      bodyFailure label body = fail (label ++ ": " ++ take 2048 (showSDocUnsafe (ppr body)))
      -- This fixture proves selected compiler dependencies and exact captured
      -- bodies. Runtime settle/resume execution is qualified separately.
      requireRetainedAnswer label prepared = do
        (_,body) <- resultBinding label prepared
        case body of
          Core.Var answer
            | nameModule_maybe (idName answer) == Just supportModule
            , nameOccName (idName answer) == mkVarOcc "answer"
            , Map.lookup (idName answer) (pprOriginalBindings prepared) == Just answerIdentity -> pure ()
          _ -> bodyFailure (label ++ ": result did not reference the selected original answer") body
      requireFreshAnswer label expected prepared = do
        (answer,answerBody) <- uniqueBinding label supportModule "answer" prepared
        unless (boxedInt expected answerBody) $
          bodyFailure (label ++ ": fresh support body was not the expected boxed Int") answerBody
        (_,body) <- resultBinding label prepared
        unless (case body of
            Core.Var selected -> idName selected == idName answer
              && Map.notMember (idName selected) (pprOriginalBindings prepared)
            _ -> boxedInt expected body) $
          bodyFailure (label ++ ": result did not select its fresh support body") body
  (_,originalAnswerBody) <- uniqueBinding "original scaffold capture" supportModule "answer" original
  unless (boxedInt 42 originalAnswerBody) $
    fail "original scaffold capture did not contain exactly boxed Int 42"
  unless (all (null . originalGroups) (scopeProducts hidden)) $
    fail "original scaffold custody selected native groups before its compiler consumer"
  case [product | product <- scopeAvailableOriginalProducts hidden
      , (originalUnit product,originalModule product) == supportOwner] of
    [product] | answerIdentity `elem` concatMap originalBinders (originalGroups product) -> pure ()
    _ -> fail "original scaffold answer was absent from its issued native availability"
  supportInterface <- case [artifact | (artifact,_,_) <- scopeInterfaces hidden
      , exactUnit artifact == fst supportOwner, exactModule artifact == snd supportOwner] of
    [artifact] -> pure artifact
    _ -> fail "generated scaffold capture lacks the home template interface"
  let templateInterface = CheckedTemplateInterface (exactUnit supportInterface)
        (exactModule supportInterface) (exactSha256 supportInterface) []
      templateImports = CheckedTemplateImports [supportOwner] [templateInterface]
      templateRoot = [(templateInterfaceUnit templateInterface,templateInterfaceModule templateInterface)]
      protected = do
        source <- T.unpack . TE.decodeUtf8 <$> BS.readFile target
        either fail pure $ replaceTemplateMarker preambleImportMarker
          ("import GeneratedScaffoldHomeSupport hiding (irrelevant)\n" ++ preambleImportMarker) source
  protectedSource <- protected
  writeFile target protectedSource
  recipe <- generatedScaffoldRecipe parserFlags templateImports protectedSource protectedSource target "Expr"
    >>= either fail pure
  freshRecipe <- generatedScaffoldRecipe parserFlags (CheckedTemplateImports [] [])
    protectedSource protectedSource target "Expr" >>= either fail pure
  let purpose = GeneratedScaffoldCompile recipe (GeneralCompile)
      hiddenSession = emptySessionScope {ssRoot=work,ssExactScope=Just hiddenPath}
      protectedImport = "import GeneratedScaffoldHomeSupport hiding (irrelevant)"
      authoredRendering template imported = do
        plan <- analyzeCellWithFlags parserFlags template imported >>= either (fail . show) pure
        either fail pure $ replaceImportRendering preambleImportMarker
          (appendImportRendering (locatedImportsRendering (prologueImports (cellPlanPrologue plan)))
            (literalImportRendering preambleImportMarker)) (literalImportRendering template)
      renderingRecipe template rendering = do
        mapped <- either fail pure
          (captureProtectedTemplateImports parserFlags template >>= renderProtectedTemplateImports 0)
        generatedScaffoldRecipeWithImportRendering parserFlags templateImports mapped
          template rendering target "Expr" >>= either fail pure
      shadowDirectory = work </> "Tidepool" </> "Internal"
      shadowPath = shadowDirectory </> "Resume.hs"
  createDirectoryIfMissing True shadowDirectory
  writeFile shadowPath "module Tidepool.Internal.Resume where\nshadow = error \"home source shadow selected\"\n"
  withResidentPipelineSelected includes $ \compile -> do
    admitted <- compile (PreparedProducts Nothing) Set.empty purpose (Just hiddenSession) target [] Nothing
    requireRetainedAnswer "admitted scaffold compiler provenance" admitted
    supportText <- T.unpack . TE.decodeUtf8 <$> BS.readFile supportPath
    writeFile supportPath (T.unpack (T.replace "answer = 42" "answer = 43" (T.pack supportText)))
    drifted <- compile (PreparedProducts Nothing) Set.empty purpose (Just hiddenSession) target [] Nothing
    requireRetainedAnswer "source drift preserves original scaffold compiler provenance" drifted
    freshDrifted <- compile (PreparedProducts Nothing) Set.empty
      (GeneratedScaffoldCompile freshRecipe GeneralCompile) Nothing target [] Nothing
    requireFreshAnswer "fresh source drift discriminator" 43 freshDrifted
    writeFile supportPath supportText
    let packageRoots = concatMap packageInterfaces (Map.elems (pprPackageImports admitted))
    selectedResumeUnit <- maybe (fail "pinned tidepool-resume package unit is unavailable") pure
      (lookupPackageName (ue_units (hsc_unit_env (prHscEnv (pprPipelineResult admitted))))
        (PackageName (fsLit "tidepool-resume")))
    packageOwner <- findImportedModule (prHscEnv (pprPipelineResult admitted))
      (mkModuleName "Tidepool.Internal.Resume") (OtherPkg selectedResumeUnit) >>= \case
        Found _ owner | moduleUnit owner == RealUnit (Definite selectedResumeUnit) -> pure owner
        _ -> fail "pinned resume package selected another owner"
    unless (any (\root -> packageModule root == "Tidepool.Internal.Resume"
        && packageUnit root == unitIdString selectedResumeUnit) packageRoots
        && moduleUnit packageOwner == RealUnit (Definite selectedResumeUnit)
        && Map.notMember (mkModuleName "Tidepool.Internal.Resume") (pprFinalizedModules admitted)) $
      fail "generated scaffold used a Resume home owner instead of the pinned package"
    let compiledModules = pprModules admitted
    resumeModule <- case [prepared | prepared <- compiledModules
        , moduleNameString (moduleName (pmModule prepared)) == "Expr"] of
      [prepared] -> pure prepared
      _ -> fail "generated scaffold did not prepare its Resume expression module"
    resumeTops <- either (fail . show) pure (preparedTopIdentities [resumeModule])
    unless (all (\entry -> any ((== entry) . symbolOccurrence) resumeTops) ["__prepared","__resume"]) $
      fail "generated scaffold did not retain its settle and resume preparation entries"
    -- Both captures consume the same fresh HOME bytes. A second, genuinely
    -- parsed authored occurrence changes source-role evidence, independently
    -- of the protected interface/native qualification above.
    let rolePath = work </> "GeneratedRoleFresh.hs"
    writeFile rolePath "module GeneratedRoleFresh where\nroleValue :: Int\nroleValue = 17\n"
    roleTemplate <- either fail pure $ replaceTemplateMarker preambleImportMarker
      ("import qualified GeneratedRoleFresh as CompilerRole\n" ++ preambleImportMarker) protectedSource
    protectedRoleRecipe <- renderingRecipe roleTemplate (literalImportRendering roleTemplate)
    writeFile target roleTemplate
    protectedRole <- compile (PreparedProducts Nothing) Set.empty
      (GeneratedScaffoldCompile protectedRoleRecipe (GeneralCompile))
      (Just hiddenSession) target [] Nothing
    overlapRendering <- authoredRendering roleTemplate "import qualified GeneratedRoleFresh as AuthoredRole\n"
    overlapRecipe <- renderingRecipe roleTemplate overlapRendering
    writeFile target (importRenderingSource overlapRendering)
    overlapRole <- compile (PreparedProducts Nothing) Set.empty
      (GeneratedScaffoldCompile overlapRecipe (GeneralCompile))
      (Just hiddenSession) target [] Nothing
    let requireRole expected prepared = do
          receipt <- maybe (fail "finite role capture lacks its actual source receipt") pure
            (preparedExactCompilation prepared)
          unless ([mask | ("none","GeneratedRoleFresh",False,"main",mask) <-
              sourceImportsHomeRoles (compilationSourceImports receipt)] == [expected]) $
            fail "finite source receipt lost the protected/authored overlap"
        consumedRole prepared =
          [(dependencySourcePath source,dependencySourceSha256 source)
          | source <- dependencySources (preparedFreshDependencies prepared)
          , takeFileName (dependencySourcePath source) == "GeneratedRoleFresh.hs"]
        publishRole expected source prepared = do
          receipt <- maybe (fail "finite role publication lacks its actual source receipt") pure
            (preparedExactCompilation prepared)
          let parent = work </> ".exact-compilations"
              directories = doesDirectoryExist parent >>= \exists ->
                if exists then Set.fromList <$> listDirectory parent else pure Set.empty
          before <- directories
          writeFile target source
          writeCheckedExactCompilation (prHscEnv (pprPipelineResult prepared)) receipt
            (preparedFreshDependencies prepared)
          after <- directories
          issued <- case Set.toList (after `Set.difference` before) of
            [name] -> BS.readFile (parent </> name </> "receipt.cbor")
            _ -> fail "finite role publication did not issue one actual receipt"
          case deserialiseFromBytes decodeTerm (BSL.fromStrict issued) of
            Right (rest,TList [TString "TPEXACTCOMPILE",TString "4",_,_,_,_,_,_,_,_,TList rows])
              | BSL.null rest
              , [mask | TList [TString "none",TString "GeneratedRoleFresh",TBool False,TString "main",TInt mask] <- rows]
                  == [expected] -> pure ()
            _ -> fail "finite v4 wire lost its actual protected/authored role projection"
    requireRole 4 protectedRole
    requireRole 5 overlapRole
    protectedReceipt <- maybe (fail "protected finite producer lost its actual receipt") pure
      (preparedExactCompilation protectedRole)
    requireUserError "finite receipt cannot replay origins over another actual capture"
      "exact compile source differs from its issued import origins" $
      writeCheckedExactCompilation (prHscEnv (pprPipelineResult protectedRole))
        protectedReceipt (preparedFreshDependencies overlapRole)
    publishRole 4 roleTemplate protectedRole
    publishRole 5 (importRenderingSource overlapRendering) overlapRole
    unless (length (consumedRole protectedRole) == 1
        && consumedRole protectedRole == consumedRole overlapRole) $
      fail "paired finite roles did not consume the same actual HOME source bytes"
    requireRetainedAnswer "protected role dependency preserves the captured native body" protectedRole
    requireRetainedAnswer "authored overlap preserves the captured native body" overlapRole
    writeFile target protectedSource
    requireHiddenSource "ordinary source import has no generated-template authority" $
      compile (PreparedProducts Nothing) Set.empty GeneralCompile (Just hiddenSession) target [] Nothing
    duplicateRendering <- authoredRendering protectedSource (protectedImport ++ "\n")
    let duplicateSource = importRenderingSource duplicateRendering
    writeFile target duplicateSource
    duplicateRecipe <- renderingRecipe protectedSource duplicateRendering
    requireHiddenSource "additional authored home import has no protected occurrence slot" $
      compile (PreparedProducts Nothing) Set.empty
        (GeneratedScaffoldCompile duplicateRecipe (GeneralCompile))
        (Just hiddenSession) target [] Nothing
    writeFile target (protectedSource ++ "\ntampered = 0 :: Int\n")
    requireUserError "changed rendered target"
      "generated scaffold target differs from its protected recipe" $
      compile (PreparedProducts Nothing) Set.empty purpose (Just hiddenSession) target [] Nothing
    writeFile target protectedSource
    copyFile "test-source-boot/fixtures/GeneratedScaffoldHelper.hs" (work </> "GeneratedScaffoldHelper.hs")
    helperRendering <- authoredRendering protectedSource "import GeneratedScaffoldHelper\n"
    let helperTarget = importRenderingSource helperRendering
    writeFile target helperTarget
    helperRecipe <- renderingRecipe protectedSource helperRendering
    requireHiddenSource "fresh helper importing hidden home support" $
      compile (PreparedProducts Nothing) Set.empty
        (GeneratedScaffoldCompile helperRecipe GeneralCompile) (Just hiddenSession) target [] Nothing
    let multilineSource = T.unpack (T.replace (T.pack protectedImport)
          "import GeneratedScaffoldHomeSupport\n  hiding (irrelevant)" (T.pack protectedSource))
    forM_
      [ ("LINE", "{-# LINE 100 \"authored.hs\" #-}\n" ++ protectedSource)
      , ("Unicode", "-- λ 界 before the generated root\n" ++ protectedSource)
      , ("multiline", multilineSource)
      ] $ \(label,rendered) -> do
        writeFile target rendered
        capturedRecipe <- generatedScaffoldRecipe parserFlags templateImports
          rendered rendered target "Expr" >>= either fail pure
        completed <- compile (PreparedProducts Nothing) Set.empty
          (GeneratedScaffoldCompile capturedRecipe (GeneralCompile))
          (Just hiddenSession) target [] Nothing
        requireRetainedAnswer (label ++ " actual driver preserves protected original") completed
        receipt <- maybe (fail (label ++ " actual driver omitted its source owner")) pure
          (preparedExactCompilation completed)
        unless (snd (sourceImportsSnapshot (compilationSourceImports receipt))
              == SHA.hash (TE.encodeUtf8 (T.pack rendered))
            && [mask | ("none","GeneratedScaffoldHomeSupport",False,"main",mask) <-
                sourceImportsHomeRoles (compilationSourceImports receipt)] == [4]) $
          fail (label ++ " actual driver changed captured bytes or protected HOME decision")
    duplicateProtected <- either fail pure $ replaceTemplateMarker preambleImportMarker
      (protectedImport ++ "\n" ++ preambleImportMarker) protectedSource
    protectedOccurrences <- either fail pure (captureProtectedTemplateImports parserFlags duplicateProtected)
    renderedOccurrences <- either fail pure (renderProtectedTemplateImports 1 protectedOccurrences)
    let renderedDuplicate = "{-# LANGUAGE PackageImports #-}\n" ++ duplicateProtected
    writeFile target renderedDuplicate
    duplicateRecipeWithProtected <- generatedScaffoldRecipeWithProtectedImports parserFlags templateImports
      renderedOccurrences duplicateProtected renderedDuplicate target "Expr" >>= either fail pure
    duplicateResult <- compile (PreparedProducts Nothing) Set.empty
      (GeneratedScaffoldCompile duplicateRecipeWithProtected (GeneralCompile))
      (Just hiddenSession) target [] Nothing
    requireRetainedAnswer "duplicate protected imports preserve original compiler provenance" duplicateResult
    missingProtected <- either fail pure
      (replaceTemplateMarker (protectedImport ++ "\n" ++ preambleImportMarker)
        preambleImportMarker duplicateProtected)
    missingRecipe <- generatedScaffoldRecipeWithProtectedImports parserFlags templateImports
      renderedOccurrences duplicateProtected ("{-# LANGUAGE PackageImports #-}\n" ++ missingProtected)
      target "Expr"
    unless (case missingRecipe of Left _ -> True; Right _ -> False) $
      fail "a missing protected duplicate retained its occurrence authority"
    let changedRestriction = T.unpack
          (T.replace "hiding (irrelevant)" "hiding (answer)" (T.pack protectedSource))
    changedRestrictionRecipe <- generatedScaffoldRecipe parserFlags templateImports
      protectedSource changedRestriction target "Expr"
    unless (case changedRestrictionRecipe of Left _ -> True; Right _ -> False) $
      fail "changed protected import list retained template authority"
    let qualifiedImport = "import qualified GeneratedScaffoldHomeSupport as CapturedTemplate"
    qualifiedSource <- either fail pure $ replaceTemplateMarker preambleImportMarker
      (qualifiedImport ++ "\n" ++ preambleImportMarker) protectedSource
    writeFile target qualifiedSource
    qualifiedRecipe <- generatedScaffoldRecipe parserFlags templateImports qualifiedSource qualifiedSource target "Expr"
      >>= either fail pure
    qualifiedResult <- compile (PreparedProducts Nothing) Set.empty
      (GeneratedScaffoldCompile qualifiedRecipe (GeneralCompile))
      (Just hiddenSession) target [] Nothing
    requireRetainedAnswer "qualified protected import preserves original compiler provenance" qualifiedResult
    let changedAlias = T.unpack (T.replace "as CapturedTemplate" "as AuthoredAlias" (T.pack qualifiedSource))
    aliasRecipe <- generatedScaffoldRecipe parserFlags templateImports qualifiedSource changedAlias target "Expr"
    unless (case aliasRecipe of Left _ -> True; Right _ -> False) $
      fail "changed qualified import alias retained protected template authority"
    writeFile target protectedSource
    wrongSeal <- generatedScaffoldRecipe parserFlags
      (CheckedTemplateImports templateRoot [templateInterface {templateInterfaceSha256=replicate 64 'f'}])
      protectedSource protectedSource target "Expr" >>= either fail pure
    requireSourceSelectionInput "changed template interface seal"
      "checked template graph interface seal changed" $
      compile (PreparedProducts Nothing) Set.empty
        (GeneratedScaffoldCompile wrongSeal GeneralCompile) (Just hiddenSession) target [] Nothing
    writeFile target protectedSource
    forM_ ["Bind","Capture"] $ \name -> do
      let rendered = T.unpack (T.replace "module Expr where" (T.pack ("module " ++ name ++ " where")) (T.pack protectedSource))
          generatedPath = work </> (name ++ ".hs")
      writeFile generatedPath rendered
      generated <- generatedScaffoldRecipe parserFlags templateImports protectedSource rendered generatedPath name
        >>= either fail pure
      checked <- compile (PreparedProducts Nothing) Set.empty
        (ExactScopeCompile (GeneratedScaffoldCompile generated (GeneralCompile)) hidden)
        (Just hiddenSession) generatedPath [] Nothing
      requireRetainedAnswer ("generated " ++ name ++ " preserves original compiler provenance") checked
    let metadataPath = work </> "CellCheck.hs"
        metadataOwner = mkModule (stringToUnit "main") (mkModuleName "CellCheck")
        metadataLogicalPath = unitString (moduleUnit metadataOwner) </>
          moduleNameSlashes (moduleName metadataOwner) ++ takeExtension metadataPath
    copyFile "test-source-boot/fixtures/GeneratedScaffoldMetadata.hs" metadataPath
    metadata <- sourceFailureDiagnostics $
      compile CheckedEnvironment Set.empty GeneralCompile (Just hiddenSession) metadataPath [] Nothing
    case metadata of
      Left diagnostics | any (\diagnostic -> sourceDiagnosticAt (mkModuleName "CellCheck") "Not in scope" diagnostic
          && dFile diagnostic == Just (metadataLogicalPath, 3, 12, 3, 33)
          && "TidepoolResume.settle" `isInfixOf` dMessage diagnostic) diagnostics -> pure ()
      Left diagnostics -> fail ("authored metadata had another source failure: " ++ show diagnostics)
      Right _ -> fail "authored metadata acquired generated scaffold package authority"
    writeFile target protectedSource
    cold <- compile (PreparedProducts Nothing) Set.empty
      (GeneratedScaffoldCompile freshRecipe GeneralCompile) Nothing target [] Nothing
    requireFreshAnswer "cold scaffold fresh compiler body" 42 cold
  putStrLn "generated scaffold compiler provenance: captured boxed Int 42, selected original binding and fresh boxed Int 43 drift discriminator; exact tidepool-resume owner and prepared/resume entries; hidden template, duplicate, alias, helper, and interface-seal controls passed"

-- Native and lexical roots share one immutable compiler capture. The witness
-- is retained only as canonical interface/Core custody in the emitted scope.
captureRetainedCompilerFixture
  :: FilePath -> IO (PreparedPipelineResult, SessionScope, ExactScope, CapturedCompilerFixture)
captureRetainedCompilerFixture work =
  captureRetainedCompilerFixtureWith "MetadataRetainedWitness.hs" [work] work

captureRetainedCompilerFixtureWith
  :: FilePath -> [FilePath] -> FilePath -> IO (PreparedPipelineResult, SessionScope, ExactScope, CapturedCompilerFixture)
captureRetainedCompilerFixtureWith witnessFixture includes work = do
  forM_ ["MetadataQuoter.hs", "MetadataQuotedTarget.hs"
    , "MetadataCurrentSourceTarget.hs"] $ \name ->
    copyFile ("test-source-boot/fixtures" </> name) (work </> name)
  copyFile ("test-source-boot/fixtures" </> witnessFixture) (work </> "MetadataRetainedWitness.hs")
  copyFile "test-source-boot/fixtures/MetadataQuoteSupportRetainedCore.hs"
    (work </> "MetadataQuoteSupport.hs")
  let source = work </> "MetadataQuoter.hs"
      helper = ("main", "MetadataQuoteSupport")
      witness = ("main", "MetadataRetainedWitness")
  original <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty CertifyHomeProductsCompile
    Nothing source includes Nothing
  originalFixture <- capturePreparedFixture work original
  scopePath <- writeGenuineExecutionScope [snd helper] [snd helper] work originalFixture
  let session = emptySessionScope {ssRoot=work,ssExactScope=Just scopePath}
  exact <- readExactScope scopePath >>= either fail pure
  let proofs = scopeModuleInterfaceProofs exact
  unless (map originalModule (scopeProducts exact) == [snd helper]
      && Map.member witness proofs
      && isJust (Map.lookup witness proofs >>= canonicalCoreArtifact)
      && maybe False (Map.member witness . canonicalRequirements) (Map.lookup helper proofs)) $
    fail "retained fixture lost its interface/Core-only compiler dependency or acquired its native product"
  pure (original, session, exact, originalFixture)

retainedExecutionThCounter :: IO ()
retainedExecutionThCounter = withTiming $ withScratch $ \work -> do
  library <- canonicalizePath "lib"
  ((original, session, exact, _), initialDiagnostics) <- captureDiagnostics $
    captureRetainedCompilerFixtureWith "MetadataRetainedAuditedWitness.hs" [work,library] work
  let originalEvidence = preparedFreshDependencies original
  when (dependencyCacheSafe originalEvidence || dependencySelectionComplete originalEvidence) $
    fail "actual retained quotation acquired ordinary source replay eligibility"
  let target = work </> "MetadataQuotedTarget.hs"
      proofs = scopeModuleInterfaceProofs exact
      witness = ("main", "MetadataRetainedWitness")
      retained = Map.keys proofs
      freshNames = Set.fromList (map mkModuleName ["MetadataQuoter", "MetadataQuotedTarget"])
      metaCount :: (String, String) -> String -> Int
      metaCount owner diagnostics = length
        [() | line <- lines diagnostics, "tidepool-meta-execution " `isPrefixOf` line
          , let fields = words line
          , ("owner_sha256=" ++ digest (TE.encodeUtf8 (T.pack (show owner)))) `elem` fields
          , ("unit=" ++ show (fst owner)) `elem` fields
          , ("module=" ++ show (snd owner)) `elem` fields
          , "owner_truncated=False" `elem` fields]
  unless (metaCount witness initialDiagnostics > 0
      && all (`Map.member` proofs)
        [("main", "Tidepool.QQ.Validate"), ("main", "Tidepool.Data.Text")]) $
    fail "audited retained original omitted its actual splice observation or genuine library closure"
  removeRetainedCompilerSources work exact
  withResidentPipelineSelected [work] $ \compile -> do
    (prepared, diagnostics) <- captureDiagnostics $ compile
      (PreparedProducts Nothing) Set.empty GeneralCompile (Just session) target [work] Nothing
    unless (hasPreparedIntResultLiteral 42 prepared
        && counterValues "exact_execution_original_load_owners" diagnostics == [fromIntegral (length retained)]
        && counterValues "exact_execution_fresh_provider_compiles" diagnostics == [1]
        && Map.keysSet (pprFinalizedModules prepared) == freshNames
        && all (\(_,owner) -> Map.notMember (mkModuleName owner) (pprProductInterfaces prepared)) retained
        && all (\(_,owner) -> ("tidepool-canonical-frontend module=" ++ owner)
          `notElem` lines diagnostics) retained
        && all (\owner -> metaCount owner diagnostics == 0) retained
        && metaCount ("main", "MetadataQuotedTarget") diagnostics > 0
        && isNothing (runMetaHook (hsc_hooks (prHscEnv (pprPipelineResult prepared))))) $
      fail "retained audited original replayed TH, lost original42, or skipped the fresh target observation"
    putStrLn ("retained TH observations: original=" ++ show (metaCount witness initialDiagnostics)
      ++ " retained=" ++ show (sum [metaCount owner diagnostics | owner <- retained])
      ++ " fresh_target=" ++ show (metaCount ("main", "MetadataQuotedTarget") diagnostics))

removeRetainedCompilerSources :: FilePath -> ExactScope -> IO ()
removeRetainedCompilerSources work exact =
  forM_ ["MetadataQuoteSupport", "MetadataRetainedWitness"] $ \owner ->
    forM_ ["hs", "hi", "o", "dyn_hi", "dyn_o", "hie"] $ \extension -> do
      let path = work </> owner ++ "." ++ extension
      unless (path `notElem` [exactPath artifact | (artifact,_,_) <- scopeInterfaces exact]) $
        fail "ordinary compiler output is also an admitted immutable interface"
      exists <- doesFileExist path
      when exists (removeFile path)

requireRetainedCompilerResult :: PreparedPipelineResult -> String -> IO ()
requireRetainedCompilerResult prepared diagnostics = do
  let retained = map mkModuleName ["MetadataQuoteSupport", "MetadataRetainedWitness"]
      fresh = Set.fromList (map mkModuleName ["MetadataQuoter", "MetadataQuotedTarget"])
  unless (hasPreparedIntResultLiteral 42 prepared
      && counterValues "exact_execution_original_load_owners" diagnostics == [2]
      && counterValues "exact_execution_fresh_provider_compiles" diagnostics == [1]
      && Map.keysSet (pprFinalizedModules prepared) == fresh
      && all (`Map.notMember` pprProductInterfaces prepared) retained
      && all (\owner -> ("tidepool-canonical-frontend module=" ++ moduleNameString owner)
          `notElem` lines diagnostics) retained) $
    fail "retained compiler load changed original42, ran a retained frontend or republished a native owner"

retainedExecutionPublication :: IO ()
retainedExecutionPublication = withTiming $ withScratch $ \work -> do
  (original, session, exact, _) <- captureRetainedCompilerFixture work
  let helper = mkModuleName "MetadataQuoteSupport"
      helperPath = work </> "MetadataQuoteSupport.hs"
      targetPath = work </> "MetadataQuotedTarget.hs"
  scopePath <- maybe (fail "retained fixture omitted issued scope") pure (ssExactScope session)
  let originalEnvironment = prHscEnv (pprPipelineResult original)
      helperFlags = [ms_hspp_opts summary | ModuleNode _ summary <-
        mgModSummaries' (hsc_mod_graph originalEnvironment), ms_mod_name summary == helper]
  unless (case helperFlags of
      [flags] -> xopt LangExt.TypeFamilies flags
        && not (xopt LangExt.TypeFamilies (hsc_dflags originalEnvironment))
      _ -> False) $
    fail "retained support must require module flags absent from the session defaults"
  originalBytes <- BS.readFile scopePath
  deferredOriginalModuleFlags work session
  removeRetainedCompilerSources work exact
  withResidentPipelineSelected [work] $ \compile -> do
    (prepared, diagnostics) <- captureDiagnostics $ compile (PreparedProducts Nothing) Set.empty GeneralCompile
      (Just session) targetPath [work] Nothing
    requireRetainedCompilerResult prepared diagnostics
    let environment = prHscEnv (pprPipelineResult prepared)
    case lookupHpt (hsc_HPT environment) helper of
      Just hmi | isJust (homeMod_bytecode (hm_linkable hmi)) -> pure ()
      _ -> fail "retained original lost its authorized GHC bytecode"
    let captured = work </> "fresh-publication"
    createDirectory captured
    originals <- newOriginalInterfaceArtifacts environment (pprFinalizedModules prepared)
      [artifact | (artifact,_,_) <- scopeInterfaces exact] captured
    _ <- captureFinalizedModuleArtifacts originals environment (pprFinalizedModules prepared)
      (pprPackageImports prepared) (preparedFreshDependencies prepared) captured
    after <- BS.readFile scopePath
    unless (after == originalBytes) $ fail "execution mutated its original immutable admission"
    copyFile "test-source-boot/fixtures/MetadataQuoteSupportChanged.hs" helperPath
    fresh <- compile (PreparedProducts Nothing) Set.empty GeneralCompile Nothing helperPath [work] Nothing
    unless (Map.member helper (pprFinalizedModules fresh)
        && Map.member helper (pprProductInterfaces fresh)) $
      fail "ordinary source refresh inherited retained execution ownership"
    ordinary <- compile (PreparedProducts Nothing) Set.empty GeneralCompile Nothing targetPath [work] Nothing
    unless (hasPreparedIntResultLiteral 43 ordinary) $
      fail "ordinary source refresh did not execute the changed current helper"
    (capturedAgain, againDiagnostics) <- captureDiagnostics $ compile
      (PreparedProducts Nothing) Set.empty GeneralCompile (Just session) targetPath [work] Nothing
    requireRetainedCompilerResult capturedAgain againDiagnostics
    afterChangedSource <- BS.readFile scopePath
    unless (afterChangedSource == originalBytes) $
      fail "capture-only execution changed its immutable admission after disk source drift"
  putStrLn "retained execution publication: cold source-less original42, compiler dependency without native product, no retained frontend/native publication, current source43 separate"

-- The exact helper makes both its fresh importer and that importer's consumer
-- deferred. Retain the actual finalized interface across request cleanup, then
-- ask GHC to validate it against the next request's source summary and HPT.
-- This checks GHC interface freshness, without issuing a new execution recipe.
deferredOriginalModuleFlags :: FilePath -> SessionScope -> IO ()
deferredOriginalModuleFlags work session = do
  forM_ ["MetadataDeferredModuleFlags.hs", "MetadataDeferredFlagsSibling.hs"] $ \name ->
    copyFile ("test-source-boot/fixtures" </> name) (work </> name)
  let owner = mkModuleName "MetadataDeferredModuleFlags"
      sibling = mkModuleName "MetadataDeferredFlagsSibling"
      target = work </> "MetadataDeferredFlagsSibling.hs"
      moduleSummary environment name = case [summary | ModuleNode _ summary <-
          mgModSummaries' (hsc_mod_graph environment), ms_mod_name summary == name] of
        [summary] -> pure summary
        _ -> fail "deferred flags fixture lacks its current source summary"
      checkFlags environment = do
        summary <- moduleSummary environment owner
        siblingSummary <- moduleSummary environment sibling
        unless (xopt LangExt.TypeFamilies (ms_hspp_opts summary)
            && not (xopt LangExt.TypeFamilies (ms_hspp_opts siblingSummary))
            && not (xopt LangExt.TypeFamilies (hsc_dflags environment))) $
          fail "deferred module flags escaped into its sibling or ambient session"
        pure summary
  withResidentPipelineSelectedRequests [work] $ \runRequest -> do
    original <- runRequest (pure ()) $ \compile -> do
      (checked, checkedDiagnostics) <- captureDiagnostics $
        compile CheckedEnvironment Set.empty GeneralCompile (Just session) target [work] Nothing
      _ <- checkFlags (crHscEnv checked)
      unless ("tidepool-checked-interface-retained module=MetadataDeferredModuleFlags consumer=MetadataDeferredFlagsSibling"
          `elem` lines checkedDiagnostics) $
        fail "module flags fixture did not retain a deferred checking interface for its sibling"
      (prepared, preparedDiagnostics) <- captureDiagnostics $
        compile (PreparedProducts Nothing) Set.empty GeneralCompile (Just session) target [work] Nothing
      _ <- checkFlags (prHscEnv (pprPipelineResult prepared))
      unless (Map.member owner (pprFinalizedModules prepared)
          && not ("tidepool-canonical-frontend module=MetadataDeferredModuleFlags"
            `elem` lines preparedDiagnostics)) $
        fail "module flags fixture did not finalize its original through the deferred frontend"
      maybe (fail "deferred original omitted its finalized interface") pure
        (Map.lookup owner (pprProductInterfaces prepared))
    runRequest (pure ()) $ \compile -> do
      checked <- compile CheckedEnvironment Set.empty GeneralCompile (Just session) target [work] Nothing
      let environment = crHscEnv checked
      summary <- checkFlags environment
      decision <- checkOldIface (scopeRetainedSummaryHscEnv summary environment) summary (Just original)
      case decision of
        UpToDateItem _ -> pure ()
        OutOfDateItem reason _ -> fail
          ("next request rejected the deferred original interface: " ++ showSDocUnsafe (ppr reason))
  putStrLn "deferred module flags: checking sibling and ambient flags isolated, finalized original fresh in next request"

exactRetainedQuoter :: IO ()
exactRetainedQuoter = withTiming $ withScratch $ \work -> do
  (original, scope, exact, originalFixture) <- captureRetainedCompilerFixture work
  let target = work </> "MetadataQuotedTarget.hs"
      helperPath = work </> "MetadataQuoteSupport.hs"
      quoterPath = work </> "MetadataQuoter.hs"
      cancelMarker = work </> "cancel-marker"
      helperKey = ("main", "MetadataQuoteSupport")
      witnessKey = ("main", "MetadataRetainedWitness")
      proofs = scopeModuleInterfaceProofs exact
  unless (helperKey `elem` map fst (scopeLexical exact)) $
    fail "retained helper is not an admitted lexical owner"
  helperProof <- maybe (fail "captured helper lacks its canonical proof") pure (Map.lookup helperKey proofs)
  witnessProof <- maybe (fail "captured compiler dependency lacks its canonical proof") pure (Map.lookup witnessKey proofs)
  core <- maybe (fail "captured helper lacks its executable Core") pure (canonicalCoreArtifact helperProof)
  scratchRoot <- addTrailingPathSeparator <$> canonicalizePath work
  corePath <- canonicalizePath (canonicalCorePath core)
  unless (scratchRoot `isPrefixOf` corePath) $
    fail "retained Core mutation must remain inside this fixture's scratch directory"
  coreBytes <- BS.readFile (canonicalCorePath core)
  scopePath <- maybe (fail "retained fixture omitted issued scope") pure (ssExactScope scope)
  originalBytes <- BS.readFile scopePath
  hiddenPath <- writeGenuineExecutionScope [snd helperKey] [] work originalFixture
  let hiddenScope = scope {ssExactScope=Just hiddenPath}
  removeRetainedCompilerSources work exact
  withResidentPipelineSelectedRequests [work] $ \runRequest -> do
    runRequest (pure ()) $ \compile -> do
      checked <- compile CheckedEnvironment Set.empty GeneralCompile (Just scope) target [work] Nothing
      unless (fmap renderType (crResultType checked) == Just "Int") $
        fail "cold retained compiler execution changed its result type"
      (native,diagnostics) <- captureDiagnostics $
        compile (PreparedProducts Nothing) Set.empty GeneralCompile (Just scope) target [work] Nothing
      requireRetainedCompilerResult native diagnostics
    let missing = canonicalCorePath core ++ ".removed"
    backupExists <- doesFileExist missing
    when backupExists (fail "retained Core removal backup already exists")
    bracket (renameFile (canonicalCorePath core) missing)
      (const (renameFile missing (canonicalCorePath core))) $ \_ ->
        runRequest (pure ()) $ \compile -> do
          refused <- try (void (compile CheckedEnvironment Set.empty GeneralCompile
            (Just scope) target [work] Nothing)) :: IO (Either IOException ())
          unless (case refused of
            Left reason -> isUserError reason && canonicalCorePath core `isInfixOf` ioeGetErrorString reason
              && "withBinaryFile: does not exist" `isInfixOf` ioeGetErrorString reason
            _ -> False) $
            fail "retained compiler execution did not refuse its exact missing Core path"
    bracket (BS.writeFile (canonicalCorePath core) (BSC.pack "corrupt retained Core"))
      (const (BS.writeFile (canonicalCorePath core) coreBytes)) $ \_ ->
        runRequest (pure ()) $ \compile -> do
          refused <- try (void (compile CheckedEnvironment Set.empty GeneralCompile
            (Just scope) target [work] Nothing)) :: IO (Either IOException ())
          unless (case refused of
            Left reason -> isUserError reason
              && "exact input differs from its selected seal" `isInfixOf` ioeGetErrorString reason
            Right _ -> False) $
            fail ("retained compiler execution changed its corrupted Core refusal: " ++ show refused)
    -- Both certificate descriptors are genuine; only this negative association
    -- places the dependency's certificate under the helper's exact owner.
    let wrongOwner (TList fields)
          | take 2 fields == map (TString . T.pack) [fst helperKey,snd helperKey]
          , length fields == 8
          , TList role <- fields !! 7
          , length role == 5 = TList (take 7 fields ++ [TList
              [head role,TString (T.pack (canonicalCertificatePath witnessProof))
              ,TString (T.pack (canonicalCertificateSha256 witnessProof)),role !! 3,role !! 4]])
        wrongOwner row = row
    originalTerm <- case deserialiseFromBytes decodeTerm (BSL.fromStrict originalBytes) of
      Right (remaining, decoded) | BSL.null remaining -> pure decoded
      Right _ -> fail "genuine retained scope has trailing CBOR bytes"
      Left failure -> fail (show failure)
    wrongOwnerTerm <- case originalTerm of
      TList fields -> case fields !! 4 of
        TList rows -> pure (TList [if index == 4 then TList (map wrongOwner rows) else field
          | (index,field) <- zip [0::Int ..] fields])
        _ -> fail "genuine retained interface inventory changed framing"
      _ -> fail "genuine retained scope changed framing"
    _ <- readExactScope scopePath >>= either fail pure
    (do
      BS.writeFile scopePath (toStrictByteString (encodeTerm wrongOwnerTerm))
      wrongOwnerResult <- readExactScope scopePath
      case wrongOwnerResult of
        Left reason | "canonical module certificate differs from exact owner or payload" `isInfixOf` reason -> pure ()
        Left reason -> fail ("wrong-owner certificate failed for another reason: " ++ reason)
        Right _ -> fail "retained compiler proof accepted another genuine certificate under the wrong owner"
      ) `finally` BS.writeFile scopePath originalBytes
    _ <- readExactScope scopePath >>= either fail pure
    restoredScopeBytes <- BS.readFile scopePath
    unless (restoredScopeBytes == originalBytes) (fail "wrong-owner certificate control changed its genuine scope")
    runRequest (pure ()) $ \compile -> do
      copyFile "test-source-boot/fixtures/MetadataQuoteSupportChanged.hs" helperPath
      (captured,diagnostics) <- captureDiagnostics $
        compile (PreparedProducts Nothing) Set.empty GeneralCompile (Just scope) target [work] Nothing
      requireRetainedCompilerResult captured diagnostics
      let currentTarget = work </> "MetadataCurrentSourceTarget.hs"
      ordinary <- compile (PreparedProducts Nothing) Set.empty GeneralCompile (Just scope)
        currentTarget [work] Nothing
      requireExactProviderImport "MetadataCurrentSourceTarget" (snd helperKey) ordinary
      unless (maybe False (isNothing . compilationSourceSelection) (preparedExactCompilation ordinary)) $
        fail "ordinary retained import acquired a current-source selection"
      -- This fixture lacks checked include authority. A genuine authored
      -- import must refuse before source drift validation can be attempted.
      authoredPurpose <- authoredCurrentImportPurpose CheckingImportTemplate currentTarget "MetadataCurrentSourceTarget"
        "import MetadataQuoteSupport (answerValue)"
      refused <- try (void (compile CheckedEnvironment Set.empty authoredPurpose (Just scope)
        currentTarget [work] Nothing)) :: IO (Either InputRejection ())
      case refused of
        Left (OriginalSourceSelectionRejected (ExecutionSourceUnavailable key)) | key == helperKey -> pure ()
        Left reason -> fail ("current import had another authority refusal: " ++ show reason)
        Right () -> fail "capture-only scope acquired checked current-source authority"
    runRequest (pure ()) $ \compile -> do
      let preprocessor = work </> "unadmitted-preprocessor"
          marker = work </> "preprocess-marker"
      writeFile preprocessor ("#!/bin/sh\n: > " ++ show marker ++ "\nexit 1\n")
      permissions <- getPermissions preprocessor
      setPermissions preprocessor permissions {executable=True}
      source <- readFile "test-source-boot/fixtures/ExecutionChangedPreprocessor.hs"
      writeFile helperPath (T.unpack (T.replace "EXECUTION_PREPROCESSOR" (T.pack preprocessor) (T.pack source)))
      (captured,diagnostics) <- captureDiagnostics $
        compile (PreparedProducts Nothing) Set.empty GeneralCompile (Just scope) target [work] Nothing
      requireRetainedCompilerResult captured diagnostics
      ran <- doesFileExist marker
      when ran (fail "retained Core execution replayed changed original preprocessing")
    runRequest (pure ()) $ \compile -> do
      source <- readFile "test-source-boot/fixtures/ExecutionCancellingQuoter.hs"
      writeFile quoterPath (T.unpack (T.replace "\"EXECUTION_CANCEL_MARKER\"" (T.pack (show cancelMarker)) (T.pack source)))
      caller <- myThreadId
      let waitForSplice = do
            started <- doesFileExist cancelMarker
            unless started (threadDelay 10000 >> waitForSplice)
          cancelAtSplice = do
            started <- timeout 60000000 waitForSplice
            case started of
              Just () -> throwTo caller ThreadKilled
              Nothing -> throwTo caller (userError "execution cancellation splice did not start")
      -- The watchdog bounds failure to reach the splice. Cancellation itself
      -- follows its real marker, independently of compiler startup duration.
      cancelled <- bracket (forkIO cancelAtSplice) killThread $ \_ ->
        try (void (compile CheckedEnvironment Set.empty GeneralCompile
          (Just scope) target [work] Nothing)) :: IO (Either SomeException ())
      began <- doesFileExist cancelMarker
      unless (began && case cancelled of
          Left reason -> fromException reason == Just ThreadKilled
          Right () -> False) $
        fail "execution cancellation did not reach the scoped splice linker"
      requireFailedCompilerTransaction "retained exact quoter cancellation" $
        timeout 1000000 (compile CheckedEnvironment Set.empty GeneralCompile
          (Just scope) target [work] Nothing)
    runRequest (pure ()) $ \compile -> do
      copyFile "test-source-boot/fixtures/MetadataQuoter.hs" quoterPath
      (recovered,diagnostics) <- captureDiagnostics $
        compile (PreparedProducts Nothing) Set.empty GeneralCompile (Just scope) target [work] Nothing
      requireRetainedCompilerResult recovered diagnostics
      when (isJust (hscCompileCoreExprHook (hsc_hooks (prHscEnv (pprPipelineResult recovered))))) $
        fail "cancelled retained execution leaked its linker hook into the next request"
      hidden <- try (void (compile CheckedEnvironment Set.empty GeneralCompile
        (Just hiddenScope) target [work] Nothing)) :: IO (Either InputRejection ())
      case hidden of
        Left (OriginalSourceSelectionRejected (ExecutionSourceUnavailable key)) | key == helperKey -> pure ()
        Left reason -> fail ("hidden import had another authority refusal: " ++ show reason)
        Right () -> fail "native/Core custody exposed its unadmitted lexical owner"
  restored <- BS.readFile (canonicalCorePath core)
  after <- BS.readFile scopePath
  unless (restored == coreBytes && after == originalBytes) $
    fail "retained compiler refusal/recovery changed immutable admission bytes"
  putStrLn "exact retained quoter: cold source-less original42, Core-only compiler dependency, missing/corrupt/wrong-owner Core refusal, capture-only source drift, no preprocessing/frontend replay, explicit current/hidden authority refusal, cancellation/recovery"

-- Execution custody comes from actual captured originals and the Rust issuer.
exactReexportQuoter :: IO ()
exactReexportQuoter = withTiming $ withScratch $ \work -> do
  forM_ ["MetadataQuoteSupport.hs","MetadataQuoter.hs","ExecutionReexportFacade.hs"
    ,"ExecutionReexportTarget.hs","MetadataCurrentSourceTarget.hs"] $ \name ->
      copyFile ("test-source-boot/fixtures" </> name) (work </> name)
  original <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty CertifyHomeProductsCompile
    Nothing (work </> "ExecutionReexportFacade.hs") [work] Nothing
  originalFixture <- capturePreparedFixture work original
  scopePath <- writeExecutionScope work originalFixture ["ExecutionReexportFacade"]
  exact <- readExactScope scopePath >>= either fail pure
  unless (("main","MetadataQuoteSupport") `elem` map fst (scopeLexical exact)) $
    fail "reexport helper is not an admitted lexical owner"
  let scope = emptySessionScope {ssRoot=work,ssExactScope=Just scopePath}
  withResidentPipelineSelected [work] $ \compile -> do
    (result,diagnostics) <- captureDiagnostics (compile (PreparedProducts Nothing) Set.empty GeneralCompile
      (Just scope) (work </> "ExecutionReexportTarget.hs") [work] Nothing)
    unless (hasPreparedIntResultLiteral 42 result) $
      fail "retained facade did not execute its original defining quoter"
    unless (counterValues "exact_execution_original_load_owners" diagnostics == [2]) $
      fail "reexport fixture did not select exactly the defining quoter and pure helper"
    let environment = prHscEnv (pprPipelineResult result)
        retainedBytecode owner = case lookupHpt (hsc_HPT environment) (mkModuleName owner) of
          Just hmi -> mi_module (hm_iface hmi) == mkModule (stringToUnit "main") (mkModuleName owner)
            && isJust (homeMod_bytecode (hm_linkable hmi))
            && isNothing (homeMod_object (hm_linkable hmi))
          Nothing -> False
        facadeLinkable = hm_linkable <$> lookupHpt (hsc_HPT environment)
          (mkModuleName "ExecutionReexportFacade")
    unless (all retainedBytecode ["MetadataQuoter","MetadataQuoteSupport"]
        && maybe False (\linkable -> isNothing (homeMod_bytecode linkable)
          && isNothing (homeMod_object linkable)) facadeLinkable
        && isNothing (hscCompileCoreExprHook (hsc_hooks environment))) $
      fail "reexport execution lost original bytecode, loaded the facade, or retained a linker hook"
    copyFile "test-source-boot/fixtures/MetadataQuoteSupportChanged.hs" (work </> "MetadataQuoteSupport.hs")
    changed <- compile (PreparedProducts Nothing) Set.empty GeneralCompile (Just scope)
      (work </> "ExecutionReexportTarget.hs") [work] Nothing
    unless (hasPreparedIntResultLiteral 42 changed) $
      fail "captured reexport changed meaning with its former helper source"
    let currentTarget = work </> "MetadataCurrentSourceTarget.hs"
    ordinary <- compile (PreparedProducts Nothing) Set.empty GeneralCompile (Just scope)
      currentTarget [work] Nothing
    requireExactProviderImport "MetadataCurrentSourceTarget" "MetadataQuoteSupport" ordinary
    unless (maybe False (isNothing . compilationSourceSelection) (preparedExactCompilation ordinary)) $
      fail "ordinary reexport helper import acquired a current-source selection"
    authoredPurpose <- authoredCurrentImportPurpose CheckingImportTemplate currentTarget "MetadataCurrentSourceTarget"
      "import MetadataQuoteSupport (answerValue)"
    currentRefusal <- try (void (compile CheckedEnvironment Set.empty authoredPurpose (Just scope)
      currentTarget [work] Nothing)) :: IO (Either InputRejection ())
    case currentRefusal of
      Left (OriginalSourceSelectionRejected (ExecutionSourceUnavailable ("main","MetadataQuoteSupport"))) -> pure ()
      Left reason -> fail ("current-source demand had another authority refusal: " ++ show reason)
      Right () -> fail "captured reexport acquired unadmitted current-source authority"
    copyFile "test-source-boot/fixtures/MetadataQuoteSupport.hs" (work </> "MetadataQuoteSupport.hs")
    recovered <- compile (PreparedProducts Nothing) Set.empty GeneralCompile (Just scope)
      (work </> "ExecutionReexportTarget.hs") [work] Nothing
    unless (hasPreparedIntResultLiteral 42 recovered) $
      fail "failed reexport admission leaked its execution targets into the next cycle"
  putStrLn "execution reexport: thin facade selects only quoter and helper, executes, and restores load targets"

data ExecutionInstanceFixture = ExecutionInstanceFixture
  { instanceFixtureRoot :: FilePath
  , instanceSealedCapture :: CapturedCompilerFixture
  , instanceClassCapture :: CapturedCompilerFixture
  }

acquireExecutionInstanceFixture :: IO ExecutionInstanceFixture
acquireExecutionInstanceFixture = mask $ \restore -> do
  root <- acquireFixtureScratch
  (restore $ withScratchFailureEvidence root $ do
    forM_ ["ExecutionClass.hs","ExecutionHiddenOrphan.hs","ExecutionSealedQuoter.hs"
      ,"ExecutionClassQuoter.hs"] $ \name ->
      copyFile ("test-source-boot/fixtures" </> name) (root </> name)
    sealed <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty CertifyHomeProductsCompile
      Nothing (root </> "ExecutionSealedQuoter.hs") [root] Nothing
    sealedCapture <- capturePreparedFixture root sealed
    classOriginal <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty CertifyHomeProductsCompile
      Nothing (root </> "ExecutionClassQuoter.hs") [root] Nothing
    classCapture <- capturePreparedFixture root classOriginal
    pure (ExecutionInstanceFixture root sealedCapture classCapture))
    `onException` releaseFixtureScratchAfterFailure root

releaseExecutionInstanceFixture :: ExecutionInstanceFixture -> IO ()
releaseExecutionInstanceFixture = releaseFixtureScratch . instanceFixtureRoot

withExecutionInstanceFixture
  :: IO ExecutionInstanceFixture -> (FilePath -> SessionScope -> SessionScope -> IO a) -> IO a
withExecutionInstanceFixture getFixture action = do
  fixture <- getFixture
  withScratchFailureEvidence (instanceFixtureRoot fixture) $ withTiming $ withScratch $ \work -> do
    forM_ ["ExecutionFreshQuoter.hs","ExecutionSealedTarget.hs","ExecutionFreshTarget.hs"
      ,"ExecutionQualifiedTarget.hs","ExecutionHiddenQuoteTarget.hs"
      ,"ExecutionClassQuoteTarget.hs","ExecutionClassQuoteHidden.hs"
      ,"ExecutionUnrelatedQuoter.hs"
      ,"ExecutionExplicitOrphanQuoter.hs","ExecutionExplicitOrphanTarget.hs"] $ \name ->
      copyFile ("test-source-boot/fixtures" </> name) (work </> name)
    scopePath <- writeExecutionScope work (instanceSealedCapture fixture) ["ExecutionSealedQuoter"]
    classScopePath <- writeExecutionScope work (instanceClassCapture fixture) ["ExecutionClassQuoter"]
    let scope = emptySessionScope {ssRoot=work,ssExactScope=Just scopePath}
        classScope = scope {ssExactScope=Just classScopePath}
    admitted <- readExactScope scopePath >>= either fail pure
    let imports owner = Map.findWithDefault [] ("main",owner) (Map.fromList (scopeLexical admitted))
    unless (("main","ExecutionHiddenOrphan") `elem` imports "ExecutionSealedQuoter"
        && null (imports "ExecutionClass")) $
      fail "instance fixture lost its genuine transitive orphan edge or added an orphan below the class"
    action work scope classScope

exactExecutionSealedInstance :: IO ExecutionInstanceFixture -> IO ()
exactExecutionSealedInstance getFixture = withExecutionInstanceFixture getFixture $ \work scope _ ->
  withResidentPipelineSelected [work] $ \compile -> do
    forM_ ["ExecutionSealedTarget.hs","ExecutionQualifiedTarget.hs"] $ \target -> do
      sealed <- compile (PreparedProducts Nothing) Set.empty GeneralCompile (Just scope) (work </> target) [work] Nothing
      let owner = takeBaseName target
      requireExactProviderImport owner "ExecutionSealedQuoter" sealed
      requirements <- either fail pure (preparedHomeRequirements sealed "main" owner)
      unless (requirements == [("main","ExecutionSealedQuoter")]) $
        fail "sealed or qualified target acquired another home requirement"
      unless (fmap renderType (prResultType (pprPipelineResult sealed)) == Just "Int"
          && hasPreparedIntResultLiteral 42 sealed) $
        fail "sealed or qualified original quoter lost its authenticated orphan dictionary"
    let target = work </> "ExecutionHiddenQuoteTarget.hs"
    (hidden,diagnostics) <- captureDiagnostics (try (compile CheckedEnvironment Set.empty GeneralCompile
      (Just scope) target [work] Nothing) :: IO (Either SourceError CheckedEnvironmentResult))
    case hidden of
      Left reason | any (sourceDiagnosticAt (mkModuleName "ExecutionHiddenQuoteTarget") "Not in scope") (diagsFromSourceError reason)
        , counterValues "exact_execution_original_load_owners" diagnostics == [0] -> pure ()
      Left reason -> fail ("hidden quoter failed for another reason: " ++ show reason)
      Right _ -> fail "hidden qualified export acquired an execution recipe"

exactExecutionTransitiveInstance :: IO ExecutionInstanceFixture -> IO ()
exactExecutionTransitiveInstance getFixture = withExecutionInstanceFixture getFixture $ \work scope _ -> do
  result <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty GeneralCompile (Just scope)
    (work </> "ExecutionFreshTarget.hs") [work] Nothing
  requireInstanceQuoterResult "transitive orphan" result
  requireExactProviderImport "ExecutionFreshQuoter" "ExecutionSealedQuoter" result

exactExecutionUnrelatedInstance :: IO ExecutionInstanceFixture -> IO ()
exactExecutionUnrelatedInstance getFixture = withExecutionInstanceFixture getFixture $ \work scope _ ->
  withResidentPipelineSelected [work] $ \compile -> do
    -- Ordinary GHC supplies the independent source-visibility oracle. Its
    -- inputs live apart from retained artifacts and exact hydration.
    withScratch $ \oracle -> do
      forM_ ["ExecutionClass.hs","ExecutionHiddenOrphan.hs","ExecutionSealedQuoter.hs"
        ,"ExecutionExplicitOrphanQuoter.hs","ExecutionExplicitOrphanTarget.hs"] $ \name ->
        copyFile ("test-source-boot/fixtures" </> name) (oracle </> name)
      let oracleTarget = oracle </> "ExecutionExplicitOrphanTarget.hs"
          oracleProvider = oracle </> "ExecutionExplicitOrphanQuoter.hs"
      ordinary <- runPipelineSelected (PreparedProducts Nothing) oracleTarget [oracle]
      requireInstanceQuoterResult "ordinary explicit orphan import" ordinary
      writeUnrelatedProvider work oracleProvider
      refused <- sourceFailureDiagnostics (runPipelineSelected (PreparedProducts Nothing) oracleTarget [oracle])
      case refused of
        Left diagnostics | any (sourceDiagnosticAt (mkModuleName "ExecutionExplicitOrphanQuoter") "No instance for") diagnostics -> pure ()
        Left diagnostics -> fail ("ordinary GHC failed for another source reason: " ++ show diagnostics)
        Right _ -> fail "ordinary GHC made a lexically unrelated orphan visible to the provider"
    -- The explicit-import control has the same class and dictionary demand.
    -- Removing only that provider's orphan edge must prevent resolution even
    -- while the target demands bytecode from the sealed original quoter.
    explicit <- compile (PreparedProducts Nothing) Set.empty GeneralCompile (Just scope)
      (work </> "ExecutionExplicitOrphanTarget.hs") [work] Nothing
    requireInstanceQuoterResult "exact explicit orphan import" explicit
    mixed <- either fail pure (preparedHomeRequirements explicit "main" "ExecutionExplicitOrphanTarget")
    fresh <- either fail pure (selectedFreshHomeRequirements (preparedFreshDependencies explicit)
      "main" "ExecutionExplicitOrphanTarget")
    unless (fresh == [("main","ExecutionExplicitOrphanQuoter")]
        && sort mixed == [("main","ExecutionExplicitOrphanQuoter"),("main","ExecutionSealedQuoter")]) $
      fail "mixed source and exact imports lost their separate views or complete requirements"
    requireExactProviderImport "ExecutionExplicitOrphanQuoter" "ExecutionHiddenOrphan" explicit
    -- Use the same provider module in both observations. This makes the
    -- missing import the sole source difference and exercises warm isolation.
    writeUnrelatedProvider work (work </> "ExecutionExplicitOrphanQuoter.hs")
    let provider = work </> "ExecutionExplicitOrphanQuoter.hs"
        target = work </> "ExecutionExplicitOrphanTarget.hs"
    exact <- maybe (fail "instance fixture omitted its issued scope") readExactScope (ssExactScope scope)
      >>= either fail pure
    let sealedOwner = ("main","ExecutionSealedQuoter")
        expectedOwners = Set.fromList [("main",owner)
          | owner <- ["ExecutionClass","ExecutionHiddenOrphan","ExecutionSealedQuoter"]]
    -- The consumed target retains canonical Core authority, but has no optional
    -- source replay recipe. Bytecode demand follows canonical interface seals.
    case executionSourceClosure (scopeExecutionGraphs exact) (scopeExecutionOwners exact)
        (scopeExecutionNativeOwners exact) [sealedOwner] of
      Left (ExecutionSourceMissing owner) | owner == sealedOwner -> pure ()
      Left reason -> fail ("sealed target source replay refused for another reason: " ++ show reason)
      Right _ -> fail "consumed sealed target unexpectedly received a source replay recipe"
    expectedOriginals <- either (fail . show) pure (retainedCompilerArtifactClosure exact
      [artifact | (artifact,_,_) <- scopeInterfaces exact] [sealedOwner])
    let actualOwners = Set.fromList [(exactUnit artifact,exactModule artifact)
          | selected <- expectedOriginals, let artifact = retainedCompilerInterface selected]
        proofs = scopeModuleInterfaceProofs exact
        hasCore owner = isJust (Map.lookup owner proofs >>= canonicalCoreArtifact)
        environment = prHscEnv (pprPipelineResult explicit)
        hasBytecode (unit,owner) = case lookupHpt (hsc_HPT environment) (mkModuleName owner) of
          Just home -> mi_module (hm_iface home) == mkModule (stringToUnit unit) (mkModuleName owner)
            && isJust (homeMod_bytecode (hm_linkable home))
          Nothing -> False
    unless (actualOwners == expectedOwners && all hasCore (Set.toList actualOwners)
        && all hasBytecode (Set.toList expectedOwners)) $
      fail ("sealed canonical execution closure lost its admitted owners, Core or loaded bytecode: "
        ++ show actualOwners)
    let orphanOwner = ("main","ExecutionHiddenOrphan")
        withoutOrphan = [artifact | (artifact,_,_) <- scopeInterfaces exact
          , (exactUnit artifact,exactModule artifact) /= orphanOwner]
    case retainedCompilerArtifactClosure exact withoutOrphan [sealedOwner] of
      Left (FinalizedExecutionDependencyMismatch owner dependency)
        | owner == sealedOwner, dependency == orphanOwner -> pure ()
      Left reason -> fail ("missing canonical orphan refused for another reason: " ++ show reason)
      Right _ -> fail "canonical bytecode selection bypassed its exact orphan dependency seal"
    sealedArtifact <- case [artifact | (artifact,_,_) <- scopeInterfaces exact
        , (exactUnit artifact,exactModule artifact) == sealedOwner] of
      [artifact] -> pure artifact
      _ -> fail "sealed canonical execution owner is missing or duplicated"
    let artifacts = [artifact | (artifact,_,_) <- scopeInterfaces exact]
        wrongRootSeal artifact
          | (exactUnit artifact,exactModule artifact) == sealedOwner = artifact {exactSha256=replicate 64 '0'}
          | otherwise = artifact
    case retainedCompilerArtifactClosure exact (map wrongRootSeal artifacts) [sealedOwner] of
      Left (FinalizedExecutionInterfaceMismatch owner) | owner == sealedOwner -> pure ()
      Left reason -> fail ("changed canonical root seal refused for another reason: " ++ show reason)
      Right _ -> fail "canonical bytecode selection admitted another root interface seal"
    case retainedCompilerArtifactClosure exact (sealedArtifact : artifacts) [sealedOwner] of
      Left (FinalizedExecutionDuplicateOwner owner) | owner == sealedOwner -> pure ()
      Left reason -> fail ("duplicate canonical owner refused for another reason: " ++ show reason)
      Right _ -> fail "canonical bytecode selection silently selected a duplicate owner"
    (rejected,diagnostics) <- captureDiagnostics (sourceFailureDiagnostics
      (compile CheckedEnvironment Set.empty GeneralCompile (Just scope) target [work] Nothing))
    case rejected of
      Left errors | any (sourceDiagnosticAt (mkModuleName "ExecutionExplicitOrphanQuoter") "No instance for") errors
        , counterValues "exact_execution_original_load_owners" diagnostics == [toInteger (length expectedOriginals)] -> pure ()
      Left errors -> fail ("unrelated provider failed for another source reason: " ++ show errors ++ "\n" ++ diagnostics)
      Right _ -> fail "unrelated provider borrowed an orphan from the execution linker graph"
    restored <- compile (PreparedProducts Nothing) Set.empty GeneralCompile (Just scope)
      (work </> "ExecutionSealedTarget.hs") [work] Nothing
    unless (hasPreparedIntResultLiteral 42 restored) $
      fail "unrelated-provider refusal leaked its execution environment"
    copyFile "test-source-boot/fixtures/ExecutionExplicitOrphanQuoter.hs" provider
    recovered <- compile (PreparedProducts Nothing) Set.empty GeneralCompile (Just scope) target [work] Nothing
    requireInstanceQuoterResult "restored explicit orphan import" recovered
    requireExactProviderImport "ExecutionExplicitOrphanQuoter" "ExecutionHiddenOrphan" recovered

-- ExactCompilation owns imports to retained interfaces. Its separate fresh
-- dependency graph contains source-lookup edges after those imports are removed.
requireExactProviderImport :: String -> String -> PreparedPipelineResult -> IO ()
requireExactProviderImport provider imported prepared = do
  compilation <- maybe (fail "instance provider lost its exact compilation evidence") pure
    (preparedExactCompilation prepared)
  requirements <- either fail pure (preparedHomeRequirements prepared "main" provider)
  unless (("main",imported) `elem` requirements) $
    fail ("complete provider requirements omitted its authored exact import: " ++ provider ++ " -> " ++ imported)
  let expected = (DependencyUnqualified,imported,False,"main")
      exactRows = [edges | (("main",owner,False),edges) <- compilationExactImports compilation
        , owner == provider]
      freshRows = [node | node <- dependencyModules (preparedFreshDependencies prepared)
        , dependencyModuleUnit node == "main", dependencyModuleName node == provider
        , not (dependencyModuleBoot node)]
  unless (case (exactRows,freshRows) of
      ([edges],[node]) -> expected `elem` edges
        && all ((/= imported) . dependencyImportName) (dependencyModuleImports node)
      _ -> False) $
    fail ("instance provider lost its authored exact import or confused fresh source lookup"
      ++ ": provider=" ++ provider ++ " expected=" ++ show expected
      ++ " exact=" ++ show exactRows
      ++ " fresh=" ++ show [map dependencyImportName (dependencyModuleImports node) | node <- freshRows])

-- These provider fixtures check the actual dictionary result inside quoteExp.
-- GHC must execute that check to produce the Int expression; floated Core
-- bindings and target optimization do not define the source-visibility oracle.
requireInstanceQuoterResult :: String -> PreparedPipelineResult -> IO ()
requireInstanceQuoterResult label prepared = do
  let result = pprPipelineResult prepared
  unless (maybe False (`eqType` intTy) (prResultType result)) $
    fail (label ++ ": checked quoter expression did not retain its GHC Int type")

exactExecutionClassInstance :: IO ExecutionInstanceFixture -> IO ()
exactExecutionClassInstance getFixture = withExecutionInstanceFixture getFixture $ \work _ scope ->
  withResidentPipelineSelected [work] $ \compile -> do
    result <- compile (PreparedProducts Nothing) Set.empty GeneralCompile (Just scope)
      (work </> "ExecutionClassQuoteTarget.hs") [work] Nothing
    unless (hasPreparedIntResultLiteral 43 result) $
      fail "class parent wildcard import lost its exported quoter method"
    let target = work </> "ExecutionClassQuoteHidden.hs"
    (hidden,diagnostics) <- captureDiagnostics (try (compile CheckedEnvironment Set.empty GeneralCompile
      (Just scope) target [work] Nothing) :: IO (Either SourceError CheckedEnvironmentResult))
    case hidden of
      Left reason | any (sourceDiagnosticAt (mkModuleName "ExecutionClassQuoteHidden") "Not in scope") (diagsFromSourceError reason)
        , counterValues "exact_execution_original_load_owners" diagnostics == [0] -> pure ()
      Left reason -> fail ("hidden class child failed for another reason: " ++ show reason)
      Right _ -> fail "hiding a class parent acquired its child quoter execution capability"

writeUnrelatedProvider :: FilePath -> FilePath -> IO ()
writeUnrelatedProvider work destination = do
  unrelated <- readFile (work </> "ExecutionUnrelatedQuoter.hs")
  writeFile destination (T.unpack (T.replace "ExecutionUnrelatedQuoter" "ExecutionExplicitOrphanQuoter" (T.pack unrelated)))

-- GHC can report a dependency source error through its logger and return
-- Failed, or throw SourceError directly. Worker and filesystem failures escape.
sourceFailureDiagnostics :: IO a -> IO (Either [Diag] a)
sourceFailureDiagnostics action = (Right <$> action) `catches`
  [ Handler (pure . Left . diagsFromSourceError)
  , Handler dependencyFailure
  , Handler structuredFailure
  ]
  where
    structuredFailure (SourceDiagnostics diagnostics) = pure (Left diagnostics)
    structuredFailure failure = throwIO failure
    dependencyFailure (DependencySourceFailure diagnostics) = pure (Left diagnostics)
    dependencyFailure failure = throwIO failure

sourceDiagnosticAt :: ModuleName -> String -> Diag -> Bool
sourceDiagnosticAt owner = diagnosticAtPath ("main" </> moduleNameSlashes owner <.> "hs")

-- A generated scaffold is parsed at its supplied location. Authored
-- module diagnostics instead use the stable unit-qualified name.
diagnosticAtPath :: FilePath -> String -> Diag -> Bool
diagnosticAtPath expected fragment diagnostic = dSeverity diagnostic == DiagError
  && fragment `isInfixOf` dMessage diagnostic
  && case dFile diagnostic of
    Just (actual,_,_,_,_) -> actual == expected
    Nothing -> False

loggerLogHookDepth :: Logger -> IO Int
loggerLogHookDepth = count 0
  where
    count depth logger
      | depth > 64 = fail "logger hook stack exceeded the fixture's finite bound"
      | otherwise = do
          remaining <- try (evaluate (popLogHook logger)) :: IO (Either SomeException Logger)
          either (const (pure depth)) (count (depth + 1)) remaining

-- Prepared results retain GHC's thread-safe lowering wrapper above the current
-- collector. Compare with an independently constructed GHC logger baseline.
assertSingleDiagnosticCollector :: Int -> HscEnv -> IO ()
assertSingleDiagnosticCollector expectedDepth environment = do
  actualDepth <- loggerLogHookDepth (hsc_logger environment)
  unless (actualDepth == expectedDepth) $
    fail ("compiler request retained diagnostic collectors from previous cycles: expected="
      ++ show expectedDepth ++ " actual=" ++ show actualDepth)

exactToOrdinary :: IO ()
exactToOrdinary = withTiming $ withScratch $ \work -> do
  bootLogger <- initLogger
  referenceLogger <- makeThreadSafe (pushLogHook id bootLogger)
  expectedLoggerDepth <- loggerLogHookDepth referenceLogger
  forM_ ["ExecutionClass.hs","ExecutionHiddenOrphan.hs","ExecutionSealedQuoter.hs"
    ,"ExecutionSealedTarget.hs","ExecutionClassQuoter.hs","ExecutionClassQuoteTarget.hs"
    ,"MetadataQuoteSupport.hs","MetadataQuoter.hs","MetadataQuotedTarget.hs"] $ \name ->
      copyFile ("test-source-boot/fixtures" </> name) (work </> name)
  ordinarySource <- BSC.unpack <$> BS.readFile (work </> "ExecutionClassQuoteTarget.hs")
  diagnosticCycle <- newIORef (0 :: Int)
  sealed <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty CertifyHomeProductsCompile
    Nothing (work </> "ExecutionSealedQuoter.hs") [work] Nothing
  sealedFixture <- capturePreparedFixture work sealed
  helper <- runPipelineSelected (PreparedProducts Nothing) (work </> "MetadataQuoteSupport.hs") [work]
  helperFixture <- capturePreparedFixture work helper
  let valueDirectory = work </> "Tidepool/Session/Val"
  createDirectoryIfMissing True valueDirectory
  copyFile "test-source-boot/fixtures/CheckedValueG2.hs" (valueDirectory </> "G2.hs")
  copyFile "test-source-boot/fixtures/CheckedValueConsumer.hs" (work </> "CheckedValueConsumer.hs")
  valueProducer <- runPipelineSelected (PreparedProducts Nothing) (work </> "CheckedValueConsumer.hs") [work]
  valueModule <- maybe (fail "invalid legacy value fixture owner") pure (parseValModule "Tidepool.Session.Val.G2")
  valueIface <- maybe (fail "legacy value producer omitted its interface") pure
    (Map.lookup (mkModuleName "Tidepool.Session.Val.G2") (pprProductInterfaces valueProducer))
  writeBinIface (targetProfile (hsc_dflags (prHscEnv (pprPipelineResult valueProducer)))) QuietBinIFace NormalCompression
    (sessionHiPath work valueModule) valueIface
  renameFile (valueDirectory </> "G2.hs") (valueDirectory </> "G2.retained-source")
  scopePath <- writeExecutionScope work sealedFixture ["ExecutionSealedQuoter"]
  hiddenPath <- writeExecutionScope work sealedFixture []
  helperPath <- writeExecutionScope work helperFixture ["MetadataQuoteSupport"]
  let scope = emptySessionScope {ssRoot=work,ssExactScope=Just scopePath}
  withResidentPipelineSelectedRequests [work] $ \runRequest -> do
    let ordinaryQuote compile = do
          diagnosticIndex <- atomicModifyIORef' diagnosticCycle $ \previous ->
            let next = previous + 1 in (next, next)
          let probe = "collectorProbe" ++ show diagnosticIndex
          writeFile (work </> "ExecutionClassQuoteTarget.hs")
            ("{-# OPTIONS_GHC -Wmissing-signatures #-}\n" ++ ordinarySource
              ++ "\n" ++ probe ++ " = ()\n")
          (result, diagnostics) <- captureDiagnostics $
            compile (PreparedProducts Nothing) Set.empty GeneralCompile Nothing
              (work </> "ExecutionClassQuoteTarget.hs") [work] Nothing
          assertSingleDiagnosticCollector expectedLoggerDepth (prHscEnv (pprPipelineResult result))
          let warnings = prWarnings (pprPipelineResult result)
              emitted = filter (\line -> "warning:" `isInfixOf` line
                && "-Wmissing-signatures" `isInfixOf` line) (lines diagnostics)
          unless (length emitted == 1 && length warnings == 1
              && all (\warning -> probe `isInfixOf` warning
                && "ExecutionClassQuoteTarget.hs" `isInfixOf` warning) warnings
              && all ("ExecutionClassQuoteTarget.hs" `isInfixOf`) emitted
              && probe `isInfixOf` diagnostics) $
            fail ("ordinary cycle lost its once-only current diagnostic: probe="
              ++ probe ++ " emitted=" ++ show (length emitted) ++ " captured=" ++ show warnings)
          unless (hasPreparedIntResultLiteral 43 result
              && not (isJust (hscCompileCoreExprHook (hsc_hooks (prHscEnv (pprPipelineResult result)))))
              && not (isJust (lookupHpt (hsc_HPT (prHscEnv (pprPipelineResult result))) (mkModuleName "ExecutionHiddenOrphan")))
              && not (isJust (lookupHpt (hsc_HPT (prHscEnv (pprPipelineResult result))) (mkModuleName "Tidepool.Session.Val.G2")))) $
            fail "ordinary request inherited an exact execution environment"
    runRequest (pure ()) $ \compile -> do
      _ <- compile (PreparedProducts Nothing) Set.empty GeneralCompile (Just scope)
        (work </> "ExecutionSealedTarget.hs") [work] Nothing
      ordinary <- compile (PreparedProducts Nothing) Set.empty CertifyHomeProductsCompile Nothing
        (work </> "ExecutionClassQuoter.hs") [work] Nothing
      unless ("ExecutionClassQuoter" `elem` preparedNames ordinary) $
        fail "ordinary certification after an exact request omitted its source owner"
      ordinaryQuote compile
      ordinaryQuote compile
      _ <- compile CheckedEnvironment Set.empty GeneralCompile (Just scope)
        (work </> "ExecutionSealedTarget.hs") [work] Nothing
      afterExactLegacy <- compile CheckedEnvironment Set.empty GeneralCompile
        (Just emptySessionScope {ssRoot=work,ssValIfaces=[valueModule]}) (work </> "CheckedValueConsumer.hs") [work] Nothing
      unless (fmap renderType (crResultType afterExactLegacy) == Just "Int") $
        fail "legacy value request inherited the preceding exact graph"
      ordinaryQuote compile
      (refused, refusalDiagnostics) <- captureDiagnostics $ try (compile CheckedEnvironment Set.empty GeneralCompile
        (Just scope {ssExactScope=Just hiddenPath}) (work </> "ExecutionSealedTarget.hs") [work] Nothing)
        :: IO (Either SomeException CheckedEnvironmentResult, String)
      unless (case refused of
        Left reason
          | Just (OriginalSourceSelectionRejected
              (ExecutionSourceUnavailable ("main", "ExecutionSealedQuoter"))) <- fromException reason ->
            not ("tidepool-timing phase=ghc_load" `isInfixOf` refusalDiagnostics)
        _ -> False) $
        fail ("hidden original did not refuse its missing source-selection authority: "
          ++ either show (const "unexpected success") refused)
      ordinaryQuote compile
    runRequest (pure ()) $ \compile -> do
      warmExact <- compile CheckedEnvironment Set.empty GeneralCompile
        (Just scope {ssExactScope=Just helperPath}) (work </> "MetadataQuotedTarget.hs") [work] Nothing
      unless (maybe False (`eqType` intTy) (crResultType warmExact)) $
        fail "exact cancellation fixture did not first establish its reusable environment"
      cancelling <- readFile "test-source-boot/fixtures/ExecutionCancellingQuoter.hs"
      let marker = work </> "cancel-marker"
      writeFile (work </> "MetadataQuoter.hs") (T.unpack (T.replace "EXECUTION_CANCEL_MARKER" (T.pack marker) (T.pack cancelling)))
      cancelled <- timeout 1500000 (compile CheckedEnvironment Set.empty GeneralCompile
        (Just scope {ssExactScope=Just helperPath}) (work </> "MetadataQuotedTarget.hs") [work] Nothing)
      started <- doesFileExist marker
      unless (isNothing cancelled && started) (fail "exact cancellation did not reach the real quoter")
      requireFailedCompilerTransaction "exact to ordinary cancellation" $
        timeout 1000000 (compile CheckedEnvironment Set.empty GeneralCompile
          (Just scope {ssExactScope=Just helperPath}) (work </> "MetadataQuotedTarget.hs") [work] Nothing)
    runRequest (pure ()) $ \compile -> do
      copyFile "test-source-boot/fixtures/MetadataQuoter.hs" (work </> "MetadataQuoter.hs")
      copyFile "test-source-boot/fixtures/MetadataQuoteSupportChanged.hs" (work </> "MetadataQuoteSupport.hs")
      afterCancel <- compile (PreparedProducts Nothing) Set.empty GeneralCompile Nothing
        (work </> "MetadataQuotedTarget.hs") [work] Nothing
      assertSingleDiagnosticCollector expectedLoggerDepth (prHscEnv (pprPipelineResult afterCancel))
      unless (hasPreparedIntResultLiteral 43 afterCancel
          && not (isJust (hscCompileCoreExprHook (hsc_hooks (prHscEnv (pprPipelineResult afterCancel)))))) $
        fail "ordinary request after cancellation reused the old helper executable"
      legacy <- compile CheckedEnvironment Set.empty GeneralCompile
        (Just emptySessionScope {ssRoot=work,ssValIfaces=[valueModule]}) (work </> "CheckedValueConsumer.hs") [work] Nothing
      unless (fmap renderType (crResultType legacy) == Just "Int") (fail "legacy value injection did not typecheck")
      ordinaryQuote compile
      provisional <- compile (PreparedProducts (Just (work </> "missing-candidates.cbor"))) Set.empty GeneralCompile Nothing
        (work </> "ExecutionClassQuoteTarget.hs") [work] Nothing
      unless (null (pprAcceptedCandidates provisional)) (fail "missing manifest unexpectedly admitted a candidate")
      ordinaryQuote compile
  putStrLn "exact to ordinary: successful, refused and cancelled scopes reset; ordinary reuse and provisional candidates remain valid"

exactExecutionValues :: IO ()
exactExecutionValues = withTiming $ withScratch $ \work -> do
  forM_ ["MetadataQuoteSupport.hs","MetadataQuoter.hs","CheckedValueQuoterProducer.hs","CheckedValueQuoterTarget.hs"] $ \name ->
    copyFile ("test-source-boot/fixtures" </> name) (work </> name)
  let marker = work </> "checked-value-quoter-executed"
      target = work </> "CheckedValueQuoterTarget.hs"
      quoter = work </> "MetadataQuoter.hs"
      ordinaryTarget = work </> "CheckedValueQuoterControl.hs"
  source <- TE.decodeUtf8 <$> BS.readFile quoter
  writeFile quoter (T.unpack (T.replace
    "quoteExp = \\_ -> pure"
    (T.pack ("quoteExp = \\_ -> runIO (writeFile " ++ show marker ++ " \"executed\") >> pure"))
    (T.replace "import MetadataQuoteSupport" "import Language.Haskell.TH.Syntax (runIO)\nimport MetadataQuoteSupport" source)))
  writeFile ordinaryTarget $ unlines
    [ "{-# LANGUAGE QuasiQuotes #-}"
    , "module CheckedValueQuoterControl where"
    , "import MetadataQuoter (answer)"
    , "__result :: Int"
    , "__result = [answer|quoted|]"
    ]
  produced <- runPipelineSelected (PreparedProducts Nothing) (work </> "CheckedValueQuoterProducer.hs") [work]
  let result = pprPipelineResult produced
  valueOwner <- maybe (fail "invalid checked value fixture owner") pure (parseValModule "Tidepool.Session.Val.G8")
  _ <- mkBoundBinders ["answer"] 8 work result
  let valuePath = sessionHiPath work valueOwner
  bytes <- BS.readFile valuePath
  let value = ExactIfaceArtifact "main" "Tidepool.Session.Val.G8" valuePath (digest bytes) []
  scopePath <- writeGenuineEmptyMetadataScope work
  base <- readExactScope scopePath >>= either fail pure
  admitted <- admitCheckedInspectionScope base [work] [value]
  let scope = emptySessionScope {ssRoot=work,ssExactScope=Just (scopeManifestPath admitted),ssValIfaces=[valueOwner]}
  withResidentPipelineSelected [work] $ \compile -> do
    positive <- compile CheckedEnvironment Set.empty GeneralCompile Nothing ordinaryTarget [work] Nothing
    case crResultType positive of
      Just inferred | eqType inferred intTy -> pure ()
      _ -> fail "ordinary positive control lost the real quoter's result type"
    positiveRan <- doesFileExist marker
    unless positiveRan (fail "ordinary positive control did not execute the instrumented quoter")
    removeFile marker
    refused <- try (compile CheckedEnvironment Set.empty
      (ExactScopeCompile GeneralCompile admitted) (Just scope) target [work] Nothing)
      :: IO (Either SomeException CheckedEnvironmentResult)
    case refused of
      Left reason | fromException reason == Just (FinalizedExecutionOwnerMissing ("main", "Tidepool.Session.Val.G8")) -> pure ()
      Left reason -> fail ("checked value execution lost its typed owner refusal: " ++ show reason)
      Right _ -> fail "checked value quoter entered GHC execution without a canonical original owner"
    ran <- doesFileExist marker
    when ran (fail "checked value refusal ran the real quoter")
    writeFile target $ unlines
      [ "{-# LANGUAGE QuasiQuotes #-}"
      , "module CheckedValueQuoterTarget where"
      , "import Tidepool.Session.Val.G8 (answer)"
      , "__result :: Int"
      , "__result = 7"
      ]
    recovered <- compile CheckedEnvironment Set.empty
      (ExactScopeCompile GeneralCompile admitted) (Just scope) target [work] Nothing
    case crResultType recovered of
      Just inferred | eqType inferred intTy -> pure ()
      _ -> fail "checked value execution refusal prevented an extension-only metadata retry"
    ranAfterRetry <- doesFileExist marker
    when ranAfterRetry (fail "extension-only metadata retry executed its unused quoter")
  putStrLn "execution values: protected value quoter refuses missing execution capability before GHC load"

-- The checkpoint effect sends Text and never observes its Text answer. Native
-- originals, rather than incidental target use, own the constructor census.
originalConstructorMetadataClosure :: FilePath -> IO ()
originalConstructorMetadataClosure effects = withTiming $ withScratch $ \work -> do
  forM_ ["OriginalTextRequest.hs", "OriginalTextConsumer.hs"] $ \file ->
    copyFile ("test-source-boot/fixtures" </> file) (work </> file)
  produced <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty CertifyHomeProductsCompile
    Nothing (work </> "OriginalTextConsumer.hs") [work,effects,"lib"] Nothing
  let env = prHscEnv (pprPipelineResult produced)
      interfaces = pprProductInterfaces produced
      entryOwner = mkModule (stringToUnit "main") (mkModuleName "OriginalTextConsumer")
      requestOwner = mkModule (stringToUnit "main") (mkModuleName "OriginalTextRequest")
  context <- prepareCompilerProjectionContext produced Map.empty entryOwner "sitedResult" [] Nothing
  preparedProducts <- prepareOriginalProducts (pprNativeInputBasis produced) env Nothing interfaces context Set.empty (pprModules produced)
  let modules = indexedHomeModules (preparedProductIndex preparedProducts)
  -- Both runs lower the same issued prepared inputs through independent caches.
  -- The timing-disabled production result supplies the semantic comparison.
  disabledCache <- newOriginalProjectionCollector
  disabled <- bracket (lookupEnv "TIDEPOOL_TIMING")
    (maybe (unsetEnv "TIDEPOOL_TIMING") (setEnv "TIDEPOOL_TIMING")) $ \_ -> do
      setEnv "TIDEPOOL_TIMING" "0"
      forM modules (projectCachedOriginalHomeModuleProducts (pprNativeInputBasis produced) disabledCache env interfaces context)
  cache <- newOriginalProjectionCollector
  cold <- forM modules (projectCachedOriginalHomeModuleProducts (pprNativeInputBasis produced) cache env interfaces context)
  warm <- forM modules (projectCachedOriginalHomeModuleProducts (pprNativeInputBasis produced) cache env interfaces context)
  unless (not (null cold) && all (not . fst) cold && all fst warm) $
    fail "original constructor control did not exercise fresh lowering and every warm cache hit"
  let settled rows withdrawn = fst (settleOriginalHomeModuleProductsWithoutOwners env Set.empty withdrawn (map snd rows))
      coldProducts = settled cold Set.empty
      warmProducts = settled warm Set.empty
      encoded products = [(owner, fmap (map projectedGroupEncodingBytes) outcome)
        | (owner, outcome) <- preparedModuleProductEncodings products]
      observations products = (preparedModuleProductOutcomes products,
        preparedModuleProductOmissions products)
      check label products = do
        cons <- either (fail . show) pure (preparedModuleProductConstructors products)
        rows <- either (fail . show) pure (metadataForConstructors cons)
        wired <- either (fail . show) pure wiredInDataCons
        let declared = Set.fromList [constructorHostId con
              | (_,Right groups) <- preparedModuleProductOutcomes products
              , group <- groups, con <- projectedConstructors (projectedBody group)]
            issued = Set.fromList (map dcmId rows)
        unless (Set.union declared (Set.fromList (map dcmId wired)) == issued) $
          fail (label ++ " metadata omitted an actual executable original constructor")
        pure (cons,rows)
  unless (all (not . fst) disabled && encoded (settled disabled Set.empty) == encoded coldProducts) $
    fail "timing changed canonical original group encodings or reused a comparison cache"
  forM_ [Set.empty, Set.singleton requestOwner] $ \withdrawn ->
    unless (observations (settled disabled withdrawn) == observations (settled cold withdrawn)
        && encoded (settled disabled withdrawn) == encoded (settled cold withdrawn)) $
      fail "timing changed actual original product outcomes, omissions or retained bytes"
  requestPrepared <- case filter ((== requestOwner) . pmModule) modules of
    [value] -> pure value
    _ -> fail "site closure control lacks its actual compiled original owner"
  -- Each fork retains its original semantics while sharing just one worker's
  -- optional wire allowance. A hit must survive timing-disabled lowering too.
  inputOwner <- newExactInputOwner
  rowCache <- newOriginalProjectionCacheWithRowOwner inputOwner
  capturedInterfaces <- newPreparedOriginalInterfaceArtifacts produced work
  iface <- originalInterfaceBody capturedInterfaces requestOwner >>= maybe (fail "missing actual request interface") pure
  let encode store products body = case lookup requestOwner (settledModuleProductRows products) of
        Just (Right (Just selection)) -> encodeSettledModuleProduct store selection body
        _ -> fail "request owner lacks its settled groups"
      issue = encode . Just
      publish store products body = do
        (hit,encoding,save) <- issue store products body
        save
        pure (hit,encoding)
      disabledProducts = settled disabled Set.empty
  (first,old) <- publish rowCache disabledProducts iface
  unless (not first && moduleProductDigest old == SHA.hash (moduleProductBytes old)) $
    fail "first row publication lost its exact singleton"
  frozen <- freezeOriginalProjectionCache rowCache
  forks <- forM [1..20 :: Int] (const (thawOriginalProjectionCache frozen))
  forM_ forks $ \fork -> do
    (hit,held) <- publish fork disabledProducts iface
    unless (hit && moduleProductInput held == moduleProductInput old && moduleProductBytes held == moduleProductBytes old) $
      fail "a recovery fork lost its current semantic groups or shared donor"
  -- Independent lowering can supply identical ordered wire inputs. Check
  -- both the hit and the current semantic result against a fresh encoder.
  (uncached,fresh,_) <- encode Nothing coldProducts iface
  (shared,current) <- publish rowCache coldProducts iface
  unless (not uncached && shared && moduleProductInput current == moduleProductInput fresh
      && moduleProductBytes fresh == moduleProductBytes old
      && moduleProductBytes current == moduleProductBytes fresh
      && moduleProductDigest current == moduleProductDigest fresh) $
    fail "independent lowering lost an exact row hit or changed current evidence"
  (sameRaw,_) <- publish rowCache warmProducts iface
  unless sameRaw (fail "matching settled projection missed its published row")
  (firstByte,rest) <- maybe (fail "empty original interface") pure (BS.uncons (artifactBytes iface))
  let mutate index = captureArtifactBytes (BS.cons (firstByte `xor` index) rest)
  heldVersions <- forM (zip [1..] forks) $ \(index,fork) -> do
    let changed = mutate index
    (hit,changedRow) <- publish fork warmProducts changed
    (entries,charged,residual) <- originalProjectionRowRetention rowCache
    unless (BS.length (artifactBytes changed) == BS.length (artifactBytes iface)
        && artifactSha256 changed /= artifactSha256 iface && not hit
        && entries == 1 && charged > 0 && charged <= residual) $
      fail "distinct recovery forks retained duplicate donors or ignored a same-size interface change"
    pure (changed,changedRow)
  when (case lookup requestOwner (settledModuleProductRows (settled warm (Set.singleton requestOwner))) of
          Just (Right (Just _)) -> True; _ -> False) $
    fail "withdrawn owner issued a row"
  commitWorldInputRetention inputOwner emptyWorldPayloads (optionalInputByteLimit (exactInputRetentionLimits inputOwner)) (pure ())
  forM_ forks $ \fork -> do
    retention <- originalProjectionRowRetention fork
    (hit,_,_) <- issue fork warmProducts (mutate 20)
    unless (retention == (0,0,0) && not hit) (fail "evicted donor survived through a frozen fork")
  forM_ ((iface,old):heldVersions) $ \(expected,held) -> do
    let (_,_,body,groups) = moduleProductInput held
        (_,_,_,originalGroups) = moduleProductInput old
    unless (body == artifactBytes expected && groups == originalGroups
        && moduleProductBytes held == moduleProductBytes (prepareModuleProductEncoding (moduleProductInput held))
        && moduleProductDigest held == SHA.hash (moduleProductBytes held)) $
      fail "eviction changed a previously issued branch's semantic groups, interface or bytes"
  commitWorldInputRetention inputOwner emptyWorldPayloads 0 (pure ())
  (restored,restoredRow) <- publish rowCache warmProducts iface
  unless (not restored && moduleProductBytes restoredRow == moduleProductBytes old) $
    fail "restoration changed the canonical singleton"
  inheritedCache <- newOriginalProjectionCache
  initialRaw <- freezeOriginalProjectionCache cache
  inheritedCount <- inheritOriginalProjectionSnapshot inheritedCache initialRaw requestOwner
  repeatedCounts <- forM [1 :: Int .. 3] $ \_ ->
    inheritOriginalProjectionSnapshot inheritedCache initialRaw requestOwner
  self <- freezeOriginalProjectionCache inheritedCache
  selfCount <- inheritOriginalProjectionSnapshot inheritedCache self requestOwner
  inherited <- lookupCachedOriginalHomeModuleProducts (pprNativeInputBasis produced)
    inheritedCache env interfaces context requestPrepared
  unrelated <- forM (filter ((/= requestOwner) . pmModule) modules) $
    lookupCachedOriginalHomeModuleProducts (pprNativeInputBasis produced)
      inheritedCache env interfaces context
  unless (inheritedCount == 1 && repeatedCounts == [0,0,0] && selfCount == 0
      && isJust inherited && all isNothing unrelated) $
    fail "canonical raw inheritance duplicated alternatives or widened selected owners"
  sourceRaw <- lookupCachedOriginalHomeModuleProducts (pprNativeInputBasis produced)
    cache env interfaces context requestPrepared
  case (sourceRaw, inherited) of
    (Just source, Just selected) -> do
      sourceIdentity <- evaluate source >>= makeStableName
      selectedIdentity <- evaluate selected >>= makeStableName
      unless (sourceIdentity == selectedIdentity) $
        fail "canonical raw inheritance rebuilt its immutable result"
    _ -> fail "canonical raw inheritance omitted its actual result"
  let requestIdentity = SymbolIdentity "main" "OriginalTextRequest" "value" "siteRequest" Nothing
      unrelatedIdentity = SymbolIdentity "projection-test-unselected" "Unselected" "value" "absent" Nothing
      projectSummary selected = projectCachedOriginalHomeModuleProducts
        (pprNativeInputBasis produced) cache env interfaces selected requestPrepared
      directSummary selected = settled
        [(False,projectRawOriginalHomeModuleProducts (pprNativeInputBasis produced)
          env interfaces selected requestPrepared)] Set.empty
      checkSummary label selected expectedHit = do
        row@(hit,_) <- projectSummary selected
        let actual = settled [row] Set.empty
            expected = directSummary selected
        unless (hit == expectedHit && observations actual == observations expected
            && encoded actual == encoded expected) $
          fail ("original projection input summary changed " ++ label)
  requestIdentities <- either (fail . show) pure (preparedTopIdentities [requestPrepared])
  unless (requestIdentity `elem` requestIdentities) $
    fail "projection summary control lacks its genuine relevant top binder"
  checkSummary "unchanged physical input" context True
  checkSummary "irrelevant entry and generation normalization"
    (context {projectionEntry=unrelatedIdentity,
      projectionRetainedGenerations=Map.insert unrelatedIdentity 91 (projectionRetainedGenerations context)}) True
  forM_ [17,18] $ \generation -> do
    let selected = context {projectionRetainedGenerations=
          Map.insert requestIdentity generation (projectionRetainedGenerations context)}
    checkSummary "changed relevant generation" selected False
    checkSummary "warm relevant generation" selected True
  let withRoot = context {projectionAuxiliaryRoots=requestIdentity : projectionAuxiliaryRoots context}
  unless (requestIdentity `notElem` projectionAuxiliaryRoots context) $
    fail "projection summary auxiliary-root control is already selected"
  checkSummary "changed relevant auxiliary root" withRoot False
  checkSummary "warm relevant auxiliary root" withRoot True
  oldCount <- inheritOriginalProjectionSnapshot inheritedCache initialRaw requestOwner
  expandedRaw <- freezeOriginalProjectionCache cache
  addedContexts <- inheritOriginalProjectionSnapshot inheritedCache expandedRaw requestOwner
  repeatedContexts <- inheritOriginalProjectionSnapshot inheritedCache expandedRaw requestOwner
  let lookupInherited selected = lookupCachedOriginalHomeModuleProducts
        (pprNativeInputBasis produced) inheritedCache env interfaces selected requestPrepared
      withGeneration generation = context {projectionRetainedGenerations=
        Map.insert requestIdentity generation (projectionRetainedGenerations context)}
  matchingContexts <- mapM lookupInherited [context, withGeneration 17, withGeneration 18, withRoot]
  missingContext <- lookupInherited (withGeneration 19)
  unless (oldCount == 0 && addedContexts == 3 && repeatedContexts == 0 && all isJust matchingContexts
      && isNothing missingContext) $
    fail "canonical raw inheritance conflated distinct projection contexts"
  let emptyPrepared = filterPreparedBindings (const False) requestPrepared
      projectEmpty = projectCachedOriginalHomeModuleProducts
        (pprNativeInputBasis produced) cache env interfaces context emptyPrepared
  changedBody <- lookupCachedOriginalHomeModuleProducts (pprNativeInputBasis produced)
    inheritedCache env interfaces context emptyPrepared
  unless (isNothing changedBody) $
    fail "canonical raw inheritance accepted a different prepared allocation"
  (emptyHit,emptyRaw) <- projectEmpty
  (emptyWarmHit,emptyWarmRaw) <- projectEmpty
  let emptyDirect = projectRawOriginalHomeModuleProducts (pprNativeInputBasis produced)
        env interfaces context emptyPrepared
      emptyExpected = settled [(False,emptyDirect)] Set.empty
  unless (not emptyHit && emptyWarmHit
      && all (\raw -> observations (settled [(False,raw)] Set.empty) == observations emptyExpected
        && encoded (settled [(False,raw)] Set.empty) == encoded emptyExpected) [emptyRaw,emptyWarmRaw]) $
    fail "projection summary conflated a same-owner changed prepared body"
  let retainedEncodings products =
        [(owner,groups) | (owner,Right groups) <- preparedModuleProductEncodings products]
  unless (map (\(owner,groups) -> (owner,map projectedGroupEncodingInput groups))
      (retainedEncodings coldProducts)
      == [(owner,groups) | (owner,Right groups) <- preparedModuleProductOutcomes coldProducts]) $
    fail "settled encoding plans lost their exact semantic groups"
  forM_ (retainedEncodings coldProducts) $ \(_,groups) -> do
    let ordinals = map (projectedOriginalOrdinal . projectedGroupEncodingInput) groups
    unless (ordinals == sort ordinals && length ordinals == Set.size (Set.fromList ordinals)) $
      fail "original encoding plans lost ascending unique ordinal order"
    forM_ groups $ \group ->
      unless (projectedGroupEncodingBytes group == encodeProjectedGroup (projectedGroupEncodingInput group)) $
        fail "retained original plan changed canonical group bytes"
  unless (map (\(owner,groups) -> (owner,length groups)) (retainedEncodings coldProducts)
      == map (\(owner,groups) -> (owner,length groups)) (retainedEncodings warmProducts)) $
    fail "warm original projection changed retained encoding plan membership"
  forM_ (zip (retainedEncodings coldProducts) (retainedEncodings warmProducts)) $
    \((_,coldGroups),(_,warmGroups)) ->
      forM_ (zip coldGroups warmGroups) $ \(coldGroup,warmGroup) -> do
        coldBytes <- evaluate (projectedGroupEncodingBytes coldGroup) >>= makeStableName
        warmBytes <- evaluate (projectedGroupEncodingBytes warmGroup) >>= makeStableName
        unless (coldBytes == warmBytes) $
          fail "warm original projection rebuilt an exact group's encoded payload"
  target <- either (fail . show) pure (projectPrepared context (filter ((== entryOwner) . pmModule) modules))
  unless (null (programSites target) && any (\global ->
      globalIdentity global == SymbolIdentity "main" "OriginalTextRequest" "value" "siteRequest" Nothing)
      (programGlobals target)) $
    fail "site closure control did not import the effectful original from a site-free target"
  (cons,coldRows) <- check "cold" coldProducts
  (_,warmRows) <- check "warm" warmProducts
  unless (coldRows == warmRows) $ fail "warm original projection lost compiler constructor provenance"
  coldSites <- either (fail . show) pure (preparedModuleProductYieldSites coldProducts)
  warmSites <- either (fail . show) pure (preparedModuleProductYieldSites warmProducts)
  let expectedSites = concatMap pmYieldSites (filter ((== requestOwner) . pmModule) modules)
      wireSites products = [siteId site
        | (owner,Right groups) <- preparedModuleProductOutcomes products
        , owner == requestOwner, group <- groups, site <- projectedSites (projectedBody group)]
      nativeSites = [site | site <- coldSites, ysOrigin site `elem` map ysOrigin expectedSites]
  forM_
    [ ("actual original site census", not (null expectedSites))
    , ("complete native original site metadata",
        Map.fromList [(ysSite site,site) | site <- nativeSites]
          == Map.fromList [(ysSite site,site) | site <- expectedSites])
    , ("warm original site metadata", coldSites == warmSites)
    , ("original wire site census",
        Set.fromList (wireSites coldProducts) == Set.fromList (map ysSite expectedSites))
    -- currentRequest delivers a host RequestScope. Native request-reply and
    -- progress signatures belong to exit-cell request sites instead.
    , ("host-answer signature role", all (isNothing . ysRequestTypeSignatures) expectedSites)
    , ("host-answer native input witnesses", all (\site -> not (null (ysInputs site))
        && length (ysInputTypeWitnesses site) == length (ysInputs site)
        && all isJust (ysInputTypeWitnesses site)) expectedSites)
    ] $ \(label, valid) -> unless valid $
      fail ("effectful original lost " ++ label ++ ": expected="
        ++ show (map ysSite expectedSites) ++ ", native=" ++ show (map ysSite nativeSites)
        ++ ", wire=" ++ show (wireSites coldProducts))
  -- Each prepared module retains siblings it defines, rather than imports.
  -- Resolve the real defining Id from this compilation's prepared owners.
  sibling <- maybe (fail "site closure control lacks the actual typed currentRequest sibling") pure
    (Map.lookup "Tidepool.Agent.Reply.Internal.currentRequest" (Map.unions (map pmSitedSiblings modules)))
  let actualFloatedOrdinals = [ordinal
        | (ordinal,(binding,_)) <- preparedBindingsWithOrdinals requestPrepared
        , any ((`Set.notMember` pmOriginalTopNames requestPrepared) . varName) (topBinders binding)
        , any ((== varName sibling) . varName)
            (preparedImportedIds (extractPreparedFacts requestOwner [binding]))]
      floatedGroups = [group
        | (owner,Right groups) <- preparedModuleProductOutcomes coldProducts
        , owner == requestOwner, group <- groups
        , projectedOriginalOrdinal group `elem` actualFloatedOrdinals]
  unless (not (null actualFloatedOrdinals)
      && length floatedGroups == length actualFloatedOrdinals
      && all (any ((`Set.member` Set.fromList (map ysSite expectedSites)) . siteId)
            . projectedSites . projectedBody) floatedGroups) $
    fail "captured floated original closure lacks its source owner's issued site/type graph"
  let independentOrdinals = Set.fromList [ordinal
        | (ordinal,(binding,_)) <- preparedBindingsWithOrdinals requestPrepared
        , any ((`elem` ["continue","independent"]) . getOccString) (topBinders binding)]
  unless (Set.size independentOrdinals == 2
      && any ((== "invalid") . getOccString . srBinder) (pmSiteRejections requestPrepared)) $
    fail "site rejection isolation lacks the genuine polymorphic rejection and independent source bindings"
  independentGroups <- either (fail . show) pure
    (projectPreparedModuleGroupsSelected context requestPrepared (Just independentOrdinals))
  let helperGroups = [group | group <- independentGroups
        , any ((== "continue") . symbolOccurrence) (projectedBinders group)]
      callerGroups = [group | group <- independentGroups
        , any ((== "independent") . symbolOccurrence) (projectedBinders group)]
  unless (length helperGroups == 1 && all (null . projectedSites . projectedBody) helperGroups
      && length callerGroups == 1 && all (not . null . projectedSites . projectedBody) callerGroups) $
    fail "an invalid source site's rejection or another site's evidence contaminated an independent helper/caller"
  withdrawnSites <- either (fail . show) pure
    (preparedModuleProductYieldSites (settled warm (Set.singleton requestOwner)))
  unless (Set.null (Set.fromList (map ysSite withdrawnSites)
      `Set.intersection` Set.fromList (map ysSite expectedSites))) $
    fail "withdrawn original retained native site authority"
  mergedSites <- either (fail . show) pure (mergeYieldSites (coldSites ++ warmSites))
  unless (mergedSites == coldSites) $ fail "equal original site evidence changed its issued metadata"
  forM_ expectedSites $ \site ->
    forM_ [[site,site {ysOrdinal=ysOrdinal site + 1}],
           [site {ysOrdinal=ysOrdinal site + 1},site],
           [site,site {ysInputTypeWitnesses=map (const Nothing) (ysInputTypeWitnesses site)}],
           [site {ysInputTypeWitnesses=map (const Nothing) (ysInputTypeWitnesses site)},site]] $ \conflict ->
      unless (mergeYieldSites conflict == Left (ysSite site)) $
        fail "conflicting site metadata silently replaced the exact original"
  let textRows = [row | row <- coldRows, dcmQualName row == "Data.Text.Text"]
  case textRows of
    [row] | dcmArity row == 3 && dcmFieldTypes row == ["Array","Int","Int"] -> pure ()
    _ -> fail "effect-only original request lacks the native Text decoder's exact metadata"
  case [row | row <- coldRows, dcmQualName row == "Data.Either.Right"] of
    [row] | dcmArity row == 1 -> pure ()
    _ -> fail "ignored Either effect answer lost its native Right constructor metadata"
  (_,withdrawnRows) <- check "withdrawn" (settled warm (Set.singleton requestOwner))
  unless (case lookup requestOwner (preparedModuleProductOutcomes (settled warm (Set.singleton requestOwner))) of
      Just (Left _) -> True
      _ -> False) $ fail "withdrawn original owner was admitted through its cached constructor census"
  duplicateRows <- either (fail . show) pure (metadataForConstructors (cons ++ cons))
  unless (duplicateRows == coldRows) $ fail "equal actual constructor provenance changed metadata"
  text <- case [issuedDataCon issued | issued <- cons, let con = issuedDataCon issued, getOccString (DC.dataConName con) == "Text",
          maybe False ((== "Data.Text.Internal") . moduleNameString . moduleName) (nameModule_maybe (DC.dataConName con))] of
    con : _ -> pure con
    [] -> fail "successful native Text metadata lost its compiler declaration"
  let name = DC.dataConName text
      clone incomingName tag = DC.mkDataCon incomingName False incomingName (DC.dataConSrcBangs text)
        [] [] [] (DC.dataConConcreteTyVars text) [] [] [] (DC.dataConOrigArgTys text)
        (DC.dataConOrigResTy text) NoPromInfo (DC.dataConTyCon text)
        tag [] (DC.dataConWorkId text)
        (case DC.dataConBoxer text of
          Nothing -> DC.NoDataConRep
          Just boxer -> DC.DCR (DC.dataConWrapId text) boxer (DC.dataConRepArgTys text)
            (DC.dataConRepStrictness text) (DC.dataConImplBangs text))
      conflict = clone name (DC.dataConTag text + 1)
      foreignName = mkExternalName (nameUnique name)
        (mkModule (stringToUnit "wrong-text-unit") (mkModuleName "Data.Text.Internal"))
        (nameOccName name) (nameSrcSpan name)
      foreignOwner = clone foreignName (DC.dataConTag text)
  let resolver = unionIdentityResolvers (map pmIdentityResolver modules)
  issuedText <- either (fail . show) pure (issueConstructor resolver text)
  issuedConflict <- either (fail . show) pure (issueConstructor resolver conflict)
  forM_ [[issuedText,issuedConflict],[issuedConflict,issuedText]] $ \incoming ->
    case metadataForConstructors incoming of
      Left (MetadataFieldConflict _ _) -> pure ()
      failure -> fail ("conflicting actual constructor metadata did not refuse: " ++ show failure)
  case issueConstructor resolver foreignOwner of
    Left _ -> pure ()
    Right _ -> fail "constructor identity accepted a name outside its exact parent owner"
  unless (Set.fromList (map dcmId withdrawnRows) `Set.isSubsetOf` Set.fromList (map dcmId coldRows)) $
    fail "withdrawing an original introduced unrelated constructor metadata"
  capture <- (== Just "1") <$> lookupEnv "TIDEPOOL_TEST_ORIGINAL_CAPTURE"
  when capture $ do
    let emit term = putStrLn ("original-comparison-cbor " ++ concatMap
          (\byte -> let value = showHex byte "" in replicate (2 - length value) '0' ++ value)
          (BS.unpack (toStrictByteString (encodeTerm term))))
        ownerTerm owner = [TString (T.pack (unitString (moduleUnit owner))),
          TString (T.pack (moduleNameString (moduleName owner)))]
        outcomeTerm (owner,outcome) = TList (ownerTerm owner ++ [case outcome of
          Left failure -> TList [TString "refused", TString (T.pack (show failure))]
          Right groups -> TList (TString "available" :
            map (TInteger . toInteger . projectedOriginalOrdinal) groups)])
    -- Group observations contain accepted settled encodings, not every raw
    -- successful projection. Rejected groups must not be forced for diagnostics.
    forM_ [(owner,encodings) | (owner,Right encodings) <- preparedModuleProductEncodings coldProducts] $
      \(owner,encodings) -> forM_ encodings $ \encoding ->
        emit (TList (TString "group" : ownerTerm owner ++
          [TInteger (toInteger (projectedOriginalOrdinal (projectedGroupEncodingInput encoding))),
            TBytes (projectedGroupEncodingBytes encoding)]))
    forM_ [("normal", coldProducts), ("withdrawn", settled cold (Set.singleton requestOwner))] $
      \(label,products) -> emit (TList [TString "settlement", TString label,
        TList (map outcomeTerm (preparedModuleProductOutcomes products)),
        TList [TList (ownerTerm owner ++ [TString (T.pack (show omissions))])
          | (owner,omissions) <- preparedModuleProductOmissions products]])

originalPackageProjection :: IO ()
originalPackageProjection = withScratch $ \work -> do
  forM_ ["PackageOriginalSupport.hs", "PackageOriginalHome.hs"] $ \name ->
    copyFile ("test-source-boot/fixtures" </> name) (work </> name)
  let valueDirectory = work </> "Tidepool/Session/Val"
  createDirectoryIfMissing True valueDirectory
  copyFile "test-source-boot/fixtures/PackageOriginalVal.hs" (valueDirectory </> "G7.hs")
  original <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty CertifyHomeProductsCompile
    Nothing (work </> "PackageOriginalSupport.hs") [work] Nothing
  let env = prHscEnv (pprPipelineResult original)
      modules = pprModules original
      context = ProjectionContext "test" "matched"
        (TargetDescriptor X86_64 LittleEndian 64 64 "sysv64" []) Map.empty Map.empty
        (SymbolIdentity "main" "PackageOriginalSupport" "value" "packageFunction" Nothing)
        [] Nothing Nothing Nothing Nothing
      imported = [referenceBinder reference | prepared <- modules
        , references <- Map.elems (preparedModuleReferenceFacts context prepared)
        , reference <- references]
        ++ [dataConWorkId member | prepared <- modules
           , (constructor, _) <- preparedConstructors
               (extractPreparedFacts (pmModule prepared) (map fst (pmBindings prepared)))
           , member <- tyConDataCons (dataConTyCon constructor)]
      packages = [preparedRootIdentity binder | binder <- imported
        , Just owner <- [nameModule_maybe (varName binder)]
        , not (isHomeUnit (hsc_home_unit env) (moduleUnit owner))]
      retained = context { projectionRetainedGenerations = Map.fromList [(identity,0) | identity <- packages] }
      executable = preparedModuleProductOutcomes (projectPreparedModuleProducts retained modules)
      sourceProducts = preparedModuleProductOutcomes (projectOriginalHomeModuleProducts (pprNativeInputBasis original) env (pprProductInterfaces original) retained mempty modules)
      coldProducts = preparedModuleProductOutcomes (projectOriginalHomeModuleProducts (pprNativeInputBasis original) env (pprProductInterfaces original) context mempty modules)
      globals outcomes = [global | (_,Right groups) <- outcomes, group <- groups
        , global <- projectedGlobals (projectedBody group)]
      packageSet = Set.fromList packages
      normalize group = group {projectedBody = (projectedBody group)
        {projectedGlobals = [if globalIdentity global `Set.member` packageSet
            then global {globalRequiredGeneration=Nothing} else global
          | global <- projectedGlobals (projectedBody group)]}}
      normalized = map (\(owner,groups) -> (owner,fmap (map normalize) groups)) executable
  verifyCertifiedGroupingOrder work original
  unless (not (null packages) && any (isJust . globalRequiredGeneration) (globals executable)
      && all (isNothing . globalRequiredGeneration) (globals sourceProducts)
      && [owner | (owner,_) <- executable] == [owner | (owner,_) <- sourceProducts]) $
    fail "original package projection changed home ownership or kept live package generations"
  unless (normalized == sourceProducts && all (isNothing . globalRequiredGeneration) (globals coldProducts)) $
    fail "original purpose changed native body, ordinals or reference shape beyond package requirement issuance"
  -- A selected original must shed a live package generation even when
  -- projecting the same ordinal as executable code would retain it.
  (provider,liveGroup) <- case
      [(prepared,group) | prepared <- modules, Just (Right groups) <- [lookup (pmModule prepared) executable]
      , group <- groups, any (isJust . globalRequiredGeneration) (projectedGlobals (projectedBody group))] of
    first : _ -> pure first
    [] -> fail "package fixture has no retained executable import"
  let ordinal = projectedOriginalOrdinal liveGroup
      selected interfaces ordinals = map projectedGroupWire <$> projectSelectedOriginalHomeGroups (pprNativeInputBasis original)
        env interfaces retained provider ordinals
      selectOne interfaces = selected interfaces (Set.singleton ordinal)
      expected = normalize liveGroup
  unless (selectOne (pprProductInterfaces original) == Right [expected] && expected /= liveGroup) $
    fail "selected original retained a package generation or changed the projected group"
  forM_ [selectOne Map.empty, selected (pprProductInterfaces original) (Set.singleton maxBound)] $ \result ->
    case result of
      Left (InvalidPreparedRepresentation _) -> pure ()
      _ -> fail "selected original accepted a missing interface or absent ordinal"
  let view = filterPreparedBindings (const True) provider
  viewCache <- newOriginalProjectionCache
  forM_ [Map.empty, pprProductInterfaces original] $ \interfaces -> do
    forM_ [False, True] $ \expectedHit -> do
      (hit,raw) <- projectCachedOriginalHomeModuleProducts (pprNativeInputBasis original)
        viewCache env interfaces retained view
      let (settled,_) = settleOriginalHomeModuleProductsWithoutOwners env Set.empty Set.empty [raw]
      case preparedModuleProductOutcomes settled of
        [(owner,Left (InvalidPreparedRepresentation _))]
          | hit == expectedHit && owner == pmModule provider -> pure ()
        _ -> fail "whole-module projection admitted a view or lost its refusal on reuse"
  let packageGlobals = filter ((`Set.member` packageSet) . globalIdentity) (globals executable)
  unless (any (isJust . globalEntrySignature) packageGlobals
      && all ((/= "Nothing") . symbolOccurrence . globalIdentity) packageGlobals
      && any (not . globalRequiredEvaluated) packageGlobals) $
    fail "actual package fixture lost function/CAF demand or imported a nullary object"
  forM_ [0,7] $ \generation -> do
    let home = SymbolIdentity "main" "PackageOriginalHome" "value" "homeValue" Nothing
        value = SymbolIdentity "main" "Tidepool.Session.Val.G7" "value" "liveValue" Nothing
        live = retained {projectionRetainedGenerations=Map.union (Map.fromList [(home,generation),(value,generation)])
          (projectionRetainedGenerations retained)}
        homeProducts = preparedModuleProductOutcomes (projectOriginalHomeModuleProducts (pprNativeInputBasis original) env (pprProductInterfaces original) live mempty modules)
    forM_ [home,value] $ \identity ->
      unless (any (\global -> globalIdentity global == identity && globalRequiredGeneration global == Just generation)
          (globals homeProducts)) $
        fail "original product weakened a live home/value generation requirement"
  let supportName = mkModuleName "PackageOriginalSupport"
      paired = pprProductInterfaces original
  supportInterface <- maybe (fail "source fixture lost its paired native interface") pure (Map.lookup supportName paired)
  let
      supportOwner = mkModule (moduleUnit (mi_module supportInterface)) supportName
      fallback map' = lookup supportOwner
        (preparedModuleProductOutcomes (projectOriginalHomeModuleProducts (pprNativeInputBasis original) env map' retained mempty modules))
  unless (fallback (Map.delete supportName paired) == lookup supportOwner executable
      && fallback (Map.insert supportName
        (set_mi_module (mkModule (stringToUnit "wrong-home-unit") supportName) supportInterface) paired)
          == lookup supportOwner executable) $
    fail "missing or wrong-unit native interface granted original product purpose"
  let incomplete = [prepared {preparedCoverage=ExactBodySubset} | prepared <- modules]
      conservative = preparedModuleProductOutcomes (projectOriginalHomeModuleProducts (pprNativeInputBasis original) env paired retained mempty incomplete)
  unless (any (isJust . globalRequiredGeneration) (globals conservative)) $
    fail "incomplete prepared coverage acquired generation-free original package requirements"
  target <- either (fail . show) pure (projectPrepared retained modules)
  coldCertificate <- certifyProjectedProducts work "cold" original coldProducts [] env >>= either fail pure
  originalOnly <- certifyProjectedProducts work "original-only" original sourceProducts [] env >>= either fail pure
  mixed <- certifyProjectedProducts work "mixed" original sourceProducts [("target",target)] env >>= either fail pure
  missingOccurrence <- case [globalIdentity global | global <- programGlobals target
      , globalIdentity global `Set.member` packageSet
      , isJust (globalRequiredGeneration global)] of
    identity : _ -> pure identity
    [] -> fail "actual target lacks a retained package global for occurrence refusal"
  let unissuedTarget = target {programGlobals =
        [if globalIdentity global == missingOccurrence
          then global {globalRequiredGeneration=Nothing} else global
        | global <- programGlobals target]}
  requireUserError "DATA target without a package occurrence"
    ("target package import lacks its occurrence: " ++ show missingOccurrence) $
    certifyProjectedProducts work "unissued-target-package" original sourceProducts [("target",unissuedTarget)] env
  certifyProjectedProducts work "duplicate-target" original sourceProducts
    [("target",target),("target",target)] env >>= \case
      Left "package projections repeat a target" -> pure ()
      other -> fail ("DATA target duplicate was not refused before issuance: " ++ show other)
  let packageOwner = \case CodecPackageOwner {} -> True; _ -> False
      retainedOwner = \case CodecRetainedOwner {} -> True; _ -> False
  coldOwners <- certificateOwners coldCertificate
  sourceOwners <- certificateOwners originalOnly
  mixedOwners <- certificateOwners mixed
  unless (any packageOwner coldOwners && any packageOwner sourceOwners
      && not (any retainedOwner sourceOwners) && any retainedOwner mixedOwners && any packageOwner mixedOwners) $
    fail "canonical certification did not preserve original Package and executable Retained values independently"
  verifyOriginalOnlyPackageRefusal work original sourceProducts originalOnly
  bad <- case packageGlobals of
    value : _ -> pure value
    [] -> fail "source fixture lacks a package global"
  let
      corrupt global | globalIdentity global == globalIdentity bad =
            global {globalIdentity=(globalIdentity global) {symbolOccurrence="$absentOriginalPackageGlobal"}}
          | otherwise = global
      invalid = [(owner,fmap (map (\group -> group {projectedBody=(projectedBody group)
            {projectedGlobals=map corrupt (projectedGlobals (projectedBody group))}})) groups)
        | (owner,groups) <- sourceProducts]
  certifyProjectedProducts work "bad-symbol" original invalid [] env >>= \case
    Left _ -> pure ()
    Right _ -> fail "original-only source global sealed a noncanonical package symbol"
  putStrLn "original package projection: functions/constructors/CAF, unchanged native shapes, home0/7, positive original+target witnesses and missing package refusal passed"

originalPackageCohort :: FilePath -> FilePath -> IO ()
originalPackageCohort coreRoot output = do
  createDirectoryIfMissing True output
  let target = output </> "OriginalPackageCohort.hs"
  copyFile "test-source-boot/fixtures/OriginalPackageCohort.hs" target
  original <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty CertifyHomeProductsCompile
    Nothing target [output,coreRoot,"lib"] Nothing
  let env = prHscEnv (pprPipelineResult original)
      modules = pprModules original
  let sources = prShippedSources (pprPipelineResult original)
  formatting <- resolveFormattingAuthority sources env
  time <- resolveTimeAuthority sources env
  json <- resolveJsonAuthority sources env
  text <- resolveTextPackageUnit env
  let context = ProjectionContext "ghc-9.12-prepared-stg" "ghc-9.12.2"
        (TargetDescriptor X86_64 LittleEndian 64 64 "sysv64" []) Map.empty Map.empty
        (SymbolIdentity "main" "Tidepool.Effects.Core" "value" "__result" Nothing)
        [] formatting time json text
      imported = [referenceBinder reference | prepared <- modules
        , references <- Map.elems (preparedModuleReferenceFacts context prepared)
        , reference <- references]
        ++ [dataConWorkId member | prepared <- modules
           , (constructor, _) <- preparedConstructors
               (extractPreparedFacts (pmModule prepared) (map fst (pmBindings prepared)))
           , member <- tyConDataCons (dataConTyCon constructor)]
      packages = Set.fromList [preparedRootIdentity binder | binder <- imported
        , Just owner <- [nameModule_maybe (varName binder)]
        , not (isHomeUnit (hsc_home_unit env) (moduleUnit owner))]
      retained = context {projectionRetainedGenerations=Map.fromSet (const 0) packages}
      executable = preparedModuleProductOutcomes (projectPreparedModuleProducts retained modules)
      products = preparedModuleProductOutcomes
        (projectOriginalHomeModuleProducts (pprNativeInputBasis original) env (pprProductInterfaces original) retained mempty modules)
      globals groups = [global | group <- groups, global <- projectedGlobals (projectedBody group)]
      names = ["Tidepool.Data.Time","Tidepool.FilePath","Tidepool.QQ.Fmt.Runtime","Tidepool.Prelude","Tidepool.Effects.Core"]
  forM_ names $ \name -> do
    (owner,groups) <- case [(owner,groups) | (owner,Right groups) <- products
      , moduleNameString (moduleName owner) == name] of
      [pair] -> pure pair
      _ -> fail ("actual cohort lost its paired original: " ++ name)
    old <- maybe (fail ("cohort lacks its executable outcome: " ++ name))
      (either (fail . show) pure) (lookup owner executable)
    unless (any (isJust . globalRequiredGeneration) (globals old)
        && all (isNothing . globalRequiredGeneration) (globals groups)) $
      fail ("cohort did not separate original package requirements: " ++ name)
    putStrLn (name ++ " groups=" ++ show (length groups)
      ++ " executable_live_globals=" ++ show (length (filter (isJust . globalRequiredGeneration) (globals old))))
  let eligible = Set.fromList [(unitString (moduleUnit owner),moduleNameString (moduleName owner))
        | (owner,Right groups) <- products, all (isNothing . globalRequiredGeneration) (globals groups)]
      evidence = preparedFreshDependencies original
  unless (dependencyCacheSafe evidence && dependencySelectionComplete evidence) $
    fail "actual original source cohort lacks complete tracked evidence"
  forM_ names $ \name -> do
    required <- either fail pure (selectedFreshHomeRequirements evidence "main" name)
    unless (all (`Set.member` eligible) required) $
      fail ("actual original cohort is not closed: " ++ name ++ " requires " ++ show required)
  certified <- certifyProjectedProducts output "cohort" original products [] env >>= either fail pure
  BS.writeFile (output </> "certified-products.cbor") certified
  fresh <- forM products $ \(owner,projected) -> do
    groups <- either (fail . show) pure projected
    let name = moduleNameString (moduleName owner)
        path = output </> ("cohort-" ++ name ++ ".hi")
    ifaceBytes <- BS.readFile path
    roots <- maybe (fail ("actual cohort lacks direct package roots: " ++ name)) pure
      (Map.lookup (moduleName owner) (pprPackageImports original))
    BS.writeFile (path ++ ".packages")
      (encodePackageImports (ExactIfaceArtifact (unitString (moduleUnit owner)) name path (digest ifaceBytes) []) roots)
    pure (T.pack (unitString (moduleUnit owner)),T.pack name,ifaceBytes,groups)
  BS.writeFile (output </> "module-products.cbor") (encodeModuleProducts fresh)
  BS.writeFile (output </> "dependency-evidence.json") (encodeDependencyEvidence evidence)
  writeFile (output </> "original-eligibility.txt") (unlines (map show (Set.toAscList eligible)))
  putStrLn "actual original cohort: Time/FilePath/Fmt.Runtime and Prelude/Core closed with generation-free package requirements and canonical package certificates"

certifyProjectedProducts :: FilePath -> String -> PreparedPipelineResult
  -> [(Module, Either ProjectionError [ProjectedGroup])]
  -> [(String,WireProgram)] -> HscEnv -> IO (Either String BS.ByteString)
certifyProjectedProducts work label original outcomes targets env = do
  moduleResults <- forM outcomes $ \(owner,projected) -> do
    let name = moduleNameString (moduleName owner)
        path = work </> (label ++ "-" ++ name ++ ".hi")
        key = (unitString (moduleUnit owner), name)
        interface = Map.lookup (moduleName owner) (pprProductInterfaces original)
          >>= \iface -> if mi_module iface == owner then Just iface else Nothing
    case interface of
      Nothing -> pure (key, ProductMissingInterface, Nothing)
      Just _ | Left _ <- projected -> pure (key, ProductProjectionRejected, Nothing)
      Just iface -> do
        groups <- either (fail . show) pure projected
        writeBinIface (targetProfile (hsc_dflags env)) QuietBinIFace NormalCompression path iface
        bytes <- BS.readFile path
        pure (key, ProductReady, Just (T.pack (fst key), T.pack name, bytes, groups))
  let fresh = [product | (_, ProductReady, Just product) <- moduleResults]
      availability = Map.fromList [(key, status) | (key, status, _) <- moduleResults]
      evidence = (preparedFreshDependencies original) {dependencyModules =
        [node {dependencyModuleProduct = Map.findWithDefault
          (dependencyModuleProduct node)
          (dependencyModuleUnit node, dependencyModuleName node) availability}
        | node <- dependencyModules (preparedFreshDependencies original)]}
      bytes = encodeModuleProducts fresh
  originals <- newOriginalInterfaceArtifacts env (pprFinalizedModules original) [] work
  finalized <- captureFinalizedModuleArtifacts originals env (pprFinalizedModules original)
    (pprPackageImports original) evidence work
  encodeCertifiedProducts env OrdinaryExecutionSource (pprProductInterfaces original) finalized [] Nothing fresh targets evidence bytes
    (encodeDependencyEvidence evidence)

certificateFacts :: BS.ByteString -> IO CertificateCodecFacts
certificateFacts bytes = withScratch $ \work -> do
  let path = work </> "compiler-products.cbor"
  BS.writeFile path bytes
  readCertificateCodecFacts work path

certificateOwners :: BS.ByteString -> IO [CodecImportOwner]
certificateOwners bytes = codecCertificateOwners <$> certificateFacts bytes

verifyOriginalOnlyPackageRefusal :: FilePath -> PreparedPipelineResult
  -> [(Module, Either ProjectionError [ProjectedGroup])] -> BS.ByteString -> IO ()
verifyOriginalOnlyPackageRefusal work original outcomes certified = do
  facts <- certificateFacts certified
  (unit,name,seal,binder) <- case codecCertificateOwners facts of
    owners | null (codecCertificateTargets facts)
      , first:_ <- [(unit,name,seal,binder)
          | CodecPackageOwner unit name seal binder <- owners] -> pure first
    _ -> fail "original-only package requirement did not issue its own positive witness"
  path <- case [path | (ownerUnit,ownerName,path,ownerSeal) <- codecCertificatePackages facts
      , (ownerUnit,ownerName,ownerSeal) == (unit,name,seal)] of
    [path] -> pure path
    _ -> fail "original-only package global lost its exact defining interface witness"
  let env = prHscEnv (pprPipelineResult original)
      owner = mkModule (stringToUnit unit) (mkModuleName name)
      missing = work </> "missing-original-package.hi"
      requireRefusal reason result = case result of
        Left actual | (reason ++ ": " ++ unit ++ ":" ++ name ++ ".") `isPrefixOf` actual -> pure ()
        Left actual -> fail ("original package fault reached another refusal: " ++ actual)
        Right _ -> fail "original-only package demand sealed without its defining interface"
  (_,location) <- readPackageInterface env owner >>= either (fail . show) pure
  unless (ml_hi_file location == path)
    (fail "original package fault does not target its actual defining interface")
  (_,witness) <- resolvePackageGlobal env binder >>= either fail pure
  unless (witness == PackageImportRoot unit name path seal)
    (fail "original package global differs from its certified defining interface")
  finder <- initFinderCache
  -- The table also carries TYPE-only and reexport sidecars. Fault the defining
  -- owner of an actual native package global, not an arbitrary table member.
  addModuleToFinder finder (GWIB owner NotBoot) location {ml_hi_file=missing}
  certifyProjectedProducts work "missing" original outcomes [] env {hsc_FC=finder}
    >>= requireRefusal "selected package interface is unavailable"
  wrong <- maybe (fail "original package fixture has no home interface for owner refusal") pure
    (Map.lookup (mkModuleName "PackageOriginalSupport") (pprProductInterfaces original))
  writeBinIface (targetProfile (hsc_dflags env)) QuietBinIFace NormalCompression missing wrong
  certifyProjectedProducts work "wrong-owner" original outcomes [] env {hsc_FC=finder}
    >>= requireRefusal "selected package interface is unavailable or changed"
  -- Restore the sealed selection itself; equal bytes at the fault path would
  -- not restore the canonical sidecar's independently authenticated origin.
  addModuleToFinder finder (GWIB owner NotBoot) location
  restored <- certifyProjectedProducts work "restored" original outcomes [] env {hsc_FC=finder}
  either fail (const (pure ())) restored

verifyCertifiedGroupingOrder :: FilePath -> PreparedPipelineResult -> IO ()
verifyCertifiedGroupingOrder work original = do
  let env = prHscEnv (pprPipelineResult original)
      emptyEvidence = DependencyEvidence False False [] [] [] []
      name = "PackageOriginalHome"
      path = work </> "certified-group-order.hi"
      source = work </> name ++ ".hs"
  iface <- maybe (fail "group ordering fixture lost its actual original interface") pure
    (Map.lookup (mkModuleName name) (pprProductInterfaces original))
  writeBinIface (targetProfile (hsc_dflags env)) QuietBinIFace NormalCompression path iface
  interfaceBytes <- BS.readFile path
  sourceBytes <- BS.readFile source
  -- The synthetic empty-global groups exercise DATA framing only. Give their
  -- empty package inventory real byte custody without claiming source admission.
  let packageBytes = encodePackageImports
        (ExactIfaceArtifact (unitString (moduleUnit (mi_module iface))) name path (digest interfaceBytes) [])
        emptyPackageImports
  BS.writeFile (path ++ ".packages") packageBytes
  base <- structuralCandidate work
  let candidate = base
        { candidateUnit = unitString (moduleUnit (mi_module iface))
        , candidateModule = name
        , candidateSource = source
        , candidateSourceSha256 = digest sourceBytes
        , candidateInterface = path
        , candidateInterfaceSha256 = digest interfaceBytes
        , candidateModuleVersion = replicate 64 '1'
        , candidateProductSha256 = replicate 64 '2'
        , candidateEvidenceSha256 = replicate 64 '3'
        , candidateImports = []
        , candidateGroups = [CandidateGroup 91 [] [], CandidateGroup 3 [] []]
        , candidatePackageImports = path ++ ".packages"
        , candidatePackageImportsSha256 = digest packageBytes
        , candidateProductPath = path ++ ".product.cbor"
        , candidateExecutionSource = Nothing
        }
  bytes <- encodeCertifiedProducts env OrdinaryExecutionSource (pprProductInterfaces original) (emptyFinalizedModuleArtifacts env) [candidate] Nothing
    [] [] emptyEvidence BS.empty BS.empty >>= either fail pure
  facts <- certificateFacts bytes
  unless (codecCertificateModules facts == [(candidateUnit candidate,name,[91,3])]
      && null (codecCertificateTargets facts) && null (codecCertificatePackages facts)
      && null (codecCertificateOwners facts)) $
    fail "certified module grouping changed nonmonotone order or acquired another inventory"
  let encode selected = encodeCertifiedProducts env OrdinaryExecutionSource (pprProductInterfaces original)
        (emptyFinalizedModuleArtifacts env) [selected] Nothing [] [] emptyEvidence BS.empty BS.empty
  verifyCandidatePackageCustody candidate interfaceBytes packageBytes bytes encode
  let absent = candidate {candidateModule="MissingOriginalInterface"}
  encodeCertifiedProducts env OrdinaryExecutionSource Map.empty (emptyFinalizedModuleArtifacts env) [absent] Nothing [] [] emptyEvidence BS.empty BS.empty >>= \case
    Left _ -> pure ()
    Right _ -> fail "cached original without its exact interface acquired a certificate"

-- The standalone DATA encoder consumes the same captured companion owner as
-- production admission. Historical aliases cannot replace or invalidate it.
verifyCandidatePackageCustody :: ModuleCandidate -> BS.ByteString -> BS.ByteString -> BS.ByteString
  -> (ModuleCandidate -> IO (Either String BS.ByteString)) -> IO ()
verifyCandidatePackageCustody candidate interfaceBytes packageBytes expected encode = do
  let interfacePath = candidateInterface candidate
      packagePath = candidatePackageImports candidate
      unavailableInterface = "candidate interface is unavailable during package capture"
      unavailablePackages = "candidate package evidence is unavailable during package capture"
      requireSame label selected = encode selected >>= \case
        Right actual | actual == expected -> pure ()
        outcome -> fail (label ++ ": captured package certification changed: " ++ show outcome)
      requireRefusal label reason selected = encode selected >>= \case
        Left actual | actual == reason -> pure ()
        outcome -> fail (label ++ ": expected " ++ reason ++ ", got " ++ show outcome)
      restore = BS.writeFile interfacePath interfaceBytes >> BS.writeFile packagePath packageBytes
  (_,custody) <- captureRequestInputTokens Nothing $ \reader -> do
    _ <- reader interfacePath (32 * 1024 * 1024)
    reader packagePath (4 * 1024 * 1024)
  let owned = candidate {candidateInputCustody=Just custody}
  (do
      BS.writeFile interfacePath "changed after capture"
      removeFile packagePath
      requireSame "changed interface and missing packages" owned
      requireRefusal "fresh candidate still needs packages" unavailablePackages candidate
      BS.writeFile packagePath "changed after capture"
      removeFile interfacePath
      requireSame "missing interface and changed packages" owned
      requireRefusal "fresh candidate still needs interface" unavailableInterface candidate
    ) `finally` restore
  requireSame "restored fresh candidate" candidate
  (_,interfaceOnly) <- captureRequestInputTokens Nothing $ \reader ->
    reader interfacePath (32 * 1024 * 1024)
  requireRefusal "missing captured package cannot fall back to readable alias" unavailablePackages
    candidate {candidateInputCustody=Just interfaceOnly}
  requireRefusal "captured package seal mismatch"
    unavailablePackages owned {candidatePackageImportsSha256=replicate 64 '0'}
  (_,empty) <- captureRequestInputTokens Nothing (const (pure ()))
  let oversized = captureArtifactBytes (BS.replicate (32 * 1024 * 1024 + 1) 0)
  largeInterface <- either fail pure (transferRequestInputBodies
    [(interfacePath,oversized),(packagePath,captureArtifactBytes packageBytes)] empty)
  requireRefusal "captured interface consumer bound" unavailableInterface candidate
    {candidateInputCustody=Just largeInterface,candidateInterfaceSha256=artifactSha256 oversized}
  let oversizedPackages = captureArtifactBytes (BS.replicate (4 * 1024 * 1024 + 1) 0)
  largePackages <- either fail pure (transferRequestInputBodies
    [(interfacePath,captureArtifactBytes interfaceBytes),(packagePath,oversizedPackages)] empty)
  requireRefusal "captured package consumer bound" unavailablePackages candidate
    {candidateInputCustody=Just largePackages,candidatePackageImportsSha256=artifactSha256 oversizedPackages}
  (do
      BS.writeFile packagePath (artifactBytes oversizedPackages)
      requireRefusal "fresh package consumer bound" unavailablePackages
        candidate {candidatePackageImportsSha256=artifactSha256 oversizedPackages}
    ) `finally` restore

-- Synthetic descriptors exercise producer group framing only. This decoder
-- does not grant them a durable certificate or compiler admission.
structuralCandidate :: FilePath -> IO ModuleCandidate
structuralCandidate work = do
  path <- writeCandidateCodecFixture work SingleGroupCandidateInventory
  readModuleCandidates path >>= \case
    Right [candidate] -> pure candidate
    Left reason -> fail ("production structural candidate codec refused: " ++ reason)
    _ -> fail "structural producer-group candidate did not decode"

-- Exhaust the three-group reference graphs and every failed-binder subset.
-- The list-based oracle recomputes all facts until no owner changes; it shares
-- neither the production reverse index nor its worklist traversal.
originalGraphClosureProperties :: IO ()
originalGraphClosureProperties = do
  let binder name = SymbolIdentity "main" "GraphModel" "value" (T.pack name) Nothing
      owned = [(binder "a",(0 :: Int,0 :: Int)),(binder "sibling",(0,1)),(binder "b",(1,0))]
      missing = binder "missing"
      groupKeys = map snd owned
      symbols = map fst owned
      recomputeGroups dependencies unavailable = close []
        where
          close blocked =
            let unavailable' = unavailable ++ [symbol | (symbol,key) <- owned, key `elem` blocked]
                expanded = [key | key <- groupKeys
                  , key `elem` blocked
                    || any (\(symbol,owner) -> owner == key && symbol `elem` unavailable') owned
                    || any (`elem` unavailable') (maybe [] id (lookup key dependencies))]
            in if expanded == blocked then blocked else close expanded
      recomputeModules dependencies blocked = close [owner | (owner,_) <- blocked]
        where
          close modules =
            let unavailable = [symbol | (symbol,(owner,_)) <- owned, owner `elem` modules]
                expanded = Set.toAscList (Set.fromList (modules ++ [owner
                  | ((owner,_),references) <- dependencies, any (`elem` unavailable) references]))
            in if expanded == Set.toAscList (Set.fromList modules) then expanded else close expanded
  forM_ [0 .. 511 :: Int] $ \edges ->
    forM_ [0 .. 7 :: Int] $ \failures ->
      forM_ [False,True] $ \externalMissing -> do
        let dependencies = [(key,[symbol | (column,symbol) <- zip [0..] symbols
                  , testBit edges (row * 3 + column)]
                  ++ [missing | externalMissing && row == 0])
              | (row,key) <- zip [0..] groupKeys]
            unavailable = [symbol | (index,symbol) <- zip [0..] symbols, testBit failures index]
              ++ [missing | externalMissing]
            expectedGroups = Set.fromList (recomputeGroups dependencies unavailable)
            expectedModules = Set.fromList (recomputeModules dependencies (Set.toList expectedGroups))
            indexed = Map.fromList [(key,Set.fromList references) | (key,references) <- dependencies]
            owners = Map.fromList owned
            actualGroups = closeUnavailableOriginalGroups indexed owners (Set.fromList unavailable)
            actualModules = closeUnavailableOriginalModules indexed owners actualGroups
        unless (actualGroups == expectedGroups && actualModules == expectedModules) $
          fail ("original graph closure differs from full recomputation: edges=" ++ show edges
            ++ ", failures=" ++ show failures ++ ", external=" ++ show externalMissing
            ++ ", expected=" ++ show (expectedGroups,expectedModules)
            ++ ", actual=" ++ show (actualGroups,actualModules))

originalNativeAvailabilityChecks
  :: HscEnv -> ExactScope -> [(String, String, [ProjectedGroup])] -> IO ()
originalNativeAvailabilityChecks environment scope emitted = do
  let owner = ("main", "ProjectionOwner")
      freshOwner = ("main", "ProjectionConsumer")
      productOwner value = (originalUnit value, originalModule value)
      available = scopeAvailableOriginalProducts scope
      -- Reconciliation only uses the issuer's coverage and semantic groups.
      reconcileAgainst selected rows = reconcileOriginalProducts selected
        [prepareModuleProductEncoding (T.pack unit,T.pack name,BS.empty,groups) | (unit,name,groups) <- rows]
      projectedOwnerKey = (T.pack (fst owner),T.pack (snd owner))
      fragment groups = prepareModuleProductEncodingFromGroups (fst projectedOwnerKey) (snd projectedOwnerKey) BS.empty
        (SelectedModuleGroups (fmap prepareProjectedGroupEncoding groups))
      reconcile selected = reconcileAgainst (Just selected)
      requireRefused selected rows = case reconcile selected rows of
        Left _ -> pure ()
        Right _ -> fail "new production replaced an admitted native carrier"
      groupsOf key = case [groups | (unit,name,groups) <- emitted, (unit,name) == key] of
        [groups] -> pure groups
        _ -> fail "native census fixture lost its unique emitted owner"
      productOf key = case filter ((== key) . productOwner) available of
        [value] -> pure value
        _ -> fail "native census fixture lost its unique admitted carrier"
      normalizedGroups = sortOn originalOrdinal . map (\group -> group
        {originalGlobals=Set.toAscList (Set.fromList (originalGlobals group))})
      replaceOwner selected = replaceAvailability selected Nothing
      replaceAvailability selected availability = readScopeVariant scope (\fields ->
        [if index == 6 then case field of
            TList rows -> TList (map (replaceRow selected availability) rows)
            _ -> field
          else field | (index,field) <- zip [0::Int ..] fields])
      replaceRow selected availability entry = case entry of
        TList [TString unit,TString name,_,_,_,_,_,descriptor,issued,classification,artifact]
          | (T.unpack unit,T.unpack name) == owner -> TList
            [text (originalUnit selected),text (originalModule selected),text (originalVersion selected)
            ,text (originalIfaceSha256 selected),text (originalProductSha256 selected)
            ,text (originalProductPath selected),TList (map (TInteger . fromIntegral . originalOrdinal) (originalGroups selected)),descriptor,maybe issued id availability,classification,artifact]
        _ -> entry
      text = TString . T.pack
      requireInvalid action = action >>= \case
        Left _ -> pure ()
        Right _ -> fail "altered native selection retained its admitted census"
  projected <- groupsOf owner
  let full = map originalGroupFromProjected projected
  fullObservations <- either fail pure (scopeAvailableNativeGroupObservations scope)
  snapshot <- productOf owner
  unless (normalizedGroups full == normalizedGroups (originalGroups snapshot)
      && length full > 1) $
    fail "full native availability differs from the actual emitted original groups"
  -- A bounded availability grant includes dependencies of its issued
  -- groups. Pick a genuine two-node closure from the Rust-issued census.
  let dependencies = Map.fromList
        [(Native.nativeGroupOrdinal group, Set.fromList
          [ordinal | global <- Native.nativeGroupGlobals group
            , Native.NativeSourceImport (unit,name,_,_,_) ordinal _ <- [Native.nativeGlobalImport global]
            , (unit,name) == owner])
          | (carrier,groups) <- fullObservations, productOwner carrier == owner, group <- groups]
      localTargets group = Set.toList <$> Map.lookup (originalOrdinal group) dependencies
  (selected,leaf) <- case [(source,target) | source <- full, target <- full
        , localTargets source == Just [originalOrdinal target], localTargets target == Just []] of
    pair:_ -> pure pair
    [] -> fail "native selection fixture needs a genuine Source edge to a leaf"
  let closure = sortOn originalOrdinal [selected,leaf]
  selectedScope <- replaceOwner (snapshot {originalGroups=[selected]}) >>= either fail pure
  zeroScope <- replaceOwner (snapshot {originalGroups=[]}) >>= either fail pure
  let row groups = [(fst owner,snd owner,groups)]
  forM_ [selectedScope,zeroScope] $ \selection -> do
    revalidateExactScope environment selection >>= either fail pure
    unchanged <- either fail pure (reconcile selection [])
    observations <- either fail pure (scopeAvailableNativeGroupObservations selection)
    unless (observations == fullObservations) $
      fail "selected roots changed authenticated native dependency observations"
    unless (scopeAvailableOriginalProducts selection == available
        && unrecoveredExactProducts unchanged == available) $
      fail "selection changed the old native payload, version or full census"
  unless (map originalGroups (filter ((== owner) . productOwner) (scopeProducts zeroScope)) == [[]]) $
    fail "zero selected groups acquired an executable root"
  -- Equal empty execution selections do not erase the issuer's namespace role.
  -- Both roles retain the same authenticated body availability.
  let withClassification classification = readScopeVariant zeroScope (\fields ->
        [if index == 6 then case field of
            TList rows -> TList [case entry of
              TList values@(TString unit:TString name:_)
                | (T.unpack unit,T.unpack name) == owner -> TList (take 9 values ++ [text classification] ++ drop 10 values)
              _ -> entry | entry <- rows]
            _ -> field
          else field | (index,field) <- zip [0::Int ..] fields])
  compilerOriginal <- withClassification "compiler-original" >>= either fail pure
  privateNative <- withClassification "private-native" >>= either fail pure
  forM_ [compilerOriginal,privateNative] $ \classified -> do
    revalidateExactScope environment classified >>= either fail pure
    unless (scopeAvailableOriginalProducts classified == available
        && [originalGroups value | value <- scopeProducts classified, productOwner value == owner] == [[]]) $
      fail "native classification changed body availability or selected execution"
  unless (owner `elem` map productOwner (scopeRecipeOriginals compilerOriginal)
      && owner `notElem` map productOwner (scopeRecipeOriginals privateNative)) $
    fail "recipe original ownership ignored the issued native classification"
  forM_ [compilerOriginal,privateNative] $ \classified -> do
    continued <- extendExactScopeGeneration classified [] [] >>= either fail pure
    hydrated <- readExactScope (scopeManifestPath classified) >>= either fail pure
    unless (scopeRecipeOriginals continued == scopeRecipeOriginals classified
        && scopeRecipeOriginals hydrated == scopeRecipeOriginals classified
        && scopeAvailableOriginalProducts continued == available) $
      fail "continuation or hydration lost native input classification"
  requireInvalid (withClassification "unknown-native-role")
  requireInvalid (readScopeVariant zeroScope (\fields ->
    [if index == 1 then text "15" else field | (index,field) <- zip [0::Int ..] fields]))
  -- Narrow only the request projection of an actual Rust-issued full census.
  -- Available groups never become executable selection, and continuation must
  -- retain this bound rather than reconstructing fullness from the census.
  let issued groups = TList [text "issued-groups",TList
        (map (TInteger . fromIntegral . originalOrdinal) groups)]
      absentOrdinal = 1 + maximum (map originalOrdinal full)
  requireInvalid (replaceAvailability (snapshot {originalGroups=[]}) (Just (issued [selected])))
  forM_ [([],[]),([],[leaf]),([],closure),([selected],closure)] $ \(selection,availability) -> do
    let boundedAvailable = [if productOwner value == owner
          then value {originalGroups=availability} else value | value <- available]
        fullSelection = if null selection then zeroScope else selectedScope
    bounded <- replaceAvailability (snapshot {originalGroups=selection}) (Just (issued availability))
      >>= either fail pure
    unless (scopeRequestSha256 bounded /= scopeRequestSha256 fullSelection) $
      fail "bounded native availability did not enter the actual request identity"
    extended <- extendExactScopeInputs bounded [] >>= either fail pure
    generation <- extendExactScopeGeneration bounded [] [] >>= either fail pure
    reread <- readExactScope (scopeManifestPath bounded) >>= either fail pure
    forM_ [bounded,extended,generation,reread] $ \retained -> do
      observations <- either fail pure (scopeAvailableNativeGroupObservations retained)
      let observed = [(originalUnit product,originalModule product,map Native.nativeGroupOrdinal groups)
            | (product,groups) <- observations]
          expected = [(originalUnit product,originalModule product,map originalOrdinal (originalGroups product))
            | product <- boundedAvailable]
      unless (observed == expected) $
        fail "native dependency observations exceeded issued group availability"
      let declared = Set.fromList (concatMap originalBinders full)
          supplied = Set.fromList (concatMap originalBinders availability)
          withheld = declared `Set.difference` supplied
          other = snapshot {originalVersion=replicate 64 '0'}
      unless (scopeWithheldNativeBinders retained (originalCarrier snapshot) == withheld
          && Set.null (scopeWithheldNativeBinders fullSelection (originalCarrier snapshot))
          && Set.null (scopeWithheldNativeBinders retained (originalCarrier other))) $
        fail "withheld dependency confused issued, unknown or differently owned binders"
      revalidateExactScope environment retained >>= either fail pure
      reconciled <- either fail pure (reconcile retained [])
      unless (scopeAvailableOriginalProducts retained == boundedAvailable
          && unrecoveredExactProducts reconciled == boundedAvailable
          && [originalGroups value | value <- scopeProducts retained, productOwner value == owner] == [selection]) $
        fail "issued native availability widened or changed executable selection during continuation"
  outside <- case filter ((`notElem` map originalOrdinal closure) . originalOrdinal) full of
    group:_ -> pure group
    [] -> fail "bounded native control has no unrelated genuine ordinal"
  requireInvalid (replaceAvailability (snapshot {originalGroups=[outside]}) (Just (issued closure)))
  requireInvalid (replaceAvailability (snapshot {originalGroups=[]}) (Just (issued [leaf,leaf])))
  requireInvalid (replaceAvailability (snapshot {originalGroups=[]})
    (Just (TList [text "issued-groups",TList [TInteger (fromIntegral absentOrdinal)]])))
  forM_ [TList [text "unknown"],TList [text "full-carrier",TList []]
        ,TList [text "issued-groups"],TList [text "issued-groups",TList [],TNull]] $ \mode ->
    requireInvalid (replaceAvailability (snapshot {originalGroups=[]}) (Just mode))
  requireInvalid (readScopeVariant scope (\fields ->
    [if index == 6 then case field of
        TList rows -> TList [case entry of
          TList values@(TString unit:TString name:_)
            | (T.unpack unit,T.unpack name) == owner -> TList (take 8 values)
          _ -> entry | entry <- rows]
        _ -> field
      else field | (index,field) <- zip [0::Int ..] fields]))
  -- Identical canonical provenance or group outlines never authorize a
  -- second native production over a complete carrier.
  let selectedRows = filter ((== originalOrdinal selected) . fromIntegral . projectedOriginalOrdinal) projected
  forM_ [selectedScope,zeroScope] $ \selection ->
    forM_ [projected,selectedRows,[]] $ \groups -> do
      requireRefused selection (row groups)
      forM_ (NE.nonEmpty groups) $ \issuedGroups ->
        case reconcileOriginalProducts (Just selection) [fragment issuedGroups] of
          Left _ -> pure ()
          Right _ -> fail "a fresh fragment replaced a complete native carrier"
  -- Even issuing every physical group across stages leaves a partial
  -- carrier. Reordering disjoint arrivals cannot change their ownership.
  whole <- maybe (fail "empty emitted owner") pure (NE.nonEmpty projected)
  rest <- maybe (fail "need a disjoint extension") pure (NE.nonEmpty (NE.tail whole))
  let first = NE.singleton (NE.head whole)
      append coverage groups = reconcileOriginalProducts Nothing [fragment groups]
        >>= extendReconciledCoverage coverage
      combine left right = append Map.empty left >>= (`append` right)
      roster = Map.fromList [(projectedOriginalOrdinal group,projectedBinders group) | group <- projected]
  split <- either fail pure (combine first rest)
  reversed <- either fail pure (combine rest first)
  together <- either fail pure (append Map.empty whole)
  unless (split == reversed && split == together
      && (nativeFragmentGroups =<< Map.lookup projectedOwnerKey split) == Just roster) $
    fail "partitioning or reordering fragments changed physical coverage"
  case append split first of
    Left _ -> pure ()
    Right _ -> fail "successive stages reissued a previously covered ordinal"
  freshGroups <- groupsOf freshOwner
  freshGroup <- case freshGroups of
    group : _ -> pure group
    [] -> fail "disjoint original control has no actual emitted group"
  let fresh = [(fst freshOwner,snd freshOwner,freshGroups)]
  unless (freshOwner `notElem` map productOwner available) $
    fail "fresh-owner control overlaps the genuine admitted inventory"
  disjoint <- either fail pure (reconcile selectedScope fresh)
  unless (unrecoveredExactProducts disjoint == available) $
    fail "disjoint production replaced or lost an admitted original"
  requireRefused selectedScope (fresh ++ fresh)
  requireRefused selectedScope [(fst freshOwner,snd freshOwner,freshGroup:freshGroups)]
  requireRefused selectedScope (fresh ++ row projected)
  ordinary <- either fail pure (reconcileAgainst Nothing fresh)
  unless (null (unrecoveredExactProducts ordinary)) $
    fail "ordinary fresh compilation acquired a retained native carrier"
  unless (case reconcileAgainst Nothing (fresh ++ fresh) of
      Left _ -> True; Right _ -> False) $
    fail "ordinary original inventory admitted duplicate fresh owners"
  -- Serialized mutations reach admission against the issuer's original census.
  let altered group = replaceOwner (snapshot {originalGroups=[group]})
  requireInvalid (altered (selected {originalOrdinal=absentOrdinal}))
  requireInvalid (replaceOwner (snapshot {originalGroups=[selected,selected]}))
  let changedDigest value = case value of
        '0':rest -> '1':rest
        _:rest -> '0':rest
        [] -> "0"
  forM_ [ snapshot {originalUnit="other-unit"}
        , snapshot {originalModule="OtherOriginal"}
        , snapshot {originalVersion=changedDigest (originalVersion snapshot)}
        , snapshot {originalIfaceSha256=changedDigest (originalIfaceSha256 snapshot)}
        , snapshot {originalProductSha256=changedDigest (originalProductSha256 snapshot)}
        ] (requireInvalid . replaceOwner)
  requireInvalid (readScopeVariant selectedScope (\fields -> take 3 fields
    ++ [TString (T.pack (changedDigest (scopeProducerSha256 selectedScope)))] ++ drop 4 fields))
  productBytes <- BS.readFile (originalProductPath snapshot)
  (BS.writeFile (originalProductPath snapshot) (BS.snoc productBytes 0)
      >> readExactScope (scopeManifestPath selectedScope) >>= \case
        Left _ -> revalidateExactScope environment selectedScope >>= \case
          Right () -> pure ()
          Left _ -> fail "captured native payload path drift invalidated terminal revalidation"
        Right _ -> fail "fresh native product acquisition accepted a mismatched current output")
    `finally` BS.writeFile (originalProductPath snapshot) productBytes
  revalidateExactScope environment selectedScope >>= either fail pure
  originalNativeCensusRoundTripChecks environment scope owner available
  retry <- either fail pure (reconcile selectedScope fresh)
  unless (unrecoveredExactProducts retry == unrecoveredExactProducts disjoint) $
    fail "refused native replacement changed a pristine retry"

-- Narrow the Rust issuer's authenticated original census through its wire descriptor.
originalNativeCensusRoundTripChecks
  :: HscEnv -> ExactScope -> (String,String) -> [ExactProduct] -> IO ()
originalNativeCensusRoundTripChecks environment scope owner available = do
  let directory = takeDirectory (scopeManifestPath scope)
      decode bytes = case deserialiseFromBytes decodeTerm (BSL.fromStrict bytes) of
        Right (remaining,value) | BSL.null remaining -> pure value
        other -> fail ("genuine native scope/certificate term did not decode: " ++ show other)
      encode = toStrictByteString . encodeTerm
      rewriteOwner transform fields = forM (zip [0::Int ..] fields) $ \(index,field) ->
        if index /= 6 then pure field else case field of
          TList rows -> TList <$> forM rows (\entry -> case entry of
            TList values@(TString unit:TString name:_)
              | (T.unpack unit,T.unpack name) == owner -> TList <$> transform values
            _ -> pure entry)
          _ -> fail "genuine scope has no native rows"
      replaceNativeField index edit values
        | length values /= 11 = fail "genuine native row has another layout"
        | otherwise = case splitAt index values of
            (before,value:after) -> do
              replacement <- edit value
              pure (before ++ [replacement] ++ after)
            _ -> fail "native mutation has another field index"
      readAltered label transform fields = do
        changed <- rewriteOwner transform fields
        let path = directory </> "native-census-" ++ label ++ ".scope.cbor"
        BS.writeFile path (encode (TList changed))
        readExactScope path
      refused label transform fields = readAltered label transform fields >>= \case
        Left _ -> pure ()
        Right _ -> fail ("altered native census was admitted: " ++ label)
  scopeBytes <- BS.readFile (scopeManifestPath scope)
  fields <- decode scopeBytes >>= \case
    TList values -> pure values
    _ -> fail "genuine native scope is not a row"
  (descriptorPath,descriptorSha) <- case
      [values | (6,TList rows) <- zip [0::Int ..] fields
        , TList values@(TString unit:TString name:_) <- rows
        , (T.unpack unit,T.unpack name) == owner] of
    [[_,_,_,_,_,_,_,TList [TString path,TString sha],TList [TString "full-carrier"],_,_]] -> pure (T.unpack path,T.unpack sha)
    _ -> fail "genuine native owner lacks its unique full-carrier descriptor"
  nativeBytes <- BS.readFile descriptorPath
  nativeTerm <- decode nativeBytes
  case nativeTerm of
    TList [TString "TPHOMEOWNERS",TInt 9,TBytes _,TList _] -> pure ()
    _ -> fail "native census control lacks an actual HOME v9 certificate"
  unless (digest nativeBytes == descriptorSha && encode nativeTerm == nativeBytes) $
    fail "actual HOME v9 bytes did not retain their canonical roundtrip and SHA"
  indexed <- readOriginalNativeCensus descriptorPath descriptorSha
  let groups = nativeCensusExactGroups indexed
      ordinals = map originalOrdinal groups
      absent = 1 + maximum (0:ordinals)
  forM_ (Native.nativeCensusGroupObservations indexed) $ \observation -> do
    let group = Native.nativeGroupExact observation
        requirement global = case Native.nativeGlobalImport global of
          Native.NativeRetainedImport{} -> False
          _ -> True
    unless (originalGlobals group == [(Native.nativeGlobalIdentity global, requirement global)
              | global <- Native.nativeGroupGlobals observation])
      (fail "native census outline differs from its full import observations")
  property <- quickCheckWithResult stdArgs {maxSuccess=128} $ forAll (sublistOf groups) $ \selection ->
    let requested = map originalOrdinal selection
    in classify (null selection) "zero selected groups"
      $ classify (not (null selection) && length selection < length groups) "proper selected projection"
      $ conjoin
        [ counterexample "ordinal projection differs from independently selected original facts"
            (selectNativeCensusGroups indexed requested == Right selection)
        , counterexample "observations lost the authenticated groups in caller order"
            (fmap (map Native.nativeGroupExact) (Native.selectNativeCensusGroupObservations indexed (reverse requested))
              == Right (reverse selection))
        , counterexample "ordinal projection changed caller order"
            (selectNativeCensusGroups indexed (reverse requested) == Right (reverse selection))
        , counterexample "absent ordinal acquired native authority"
            (case selectNativeCensusGroups indexed [absent] of Left _ -> True; Right _ -> False)
        , counterexample "duplicate ordinal acquired duplicate native authority"
            (case requested of [] -> True; ordinal:_ -> case selectNativeCensusGroups indexed (ordinal:requested) of Left _ -> True; Right _ -> False)
        ]
  unless (isSuccess property) (fail "authenticated native census ordinal projection property failed")
  zero <- readAltered "zero-selection" (replaceNativeField 6 (const (pure (TList [])))) fields
    >>= either fail pure
  unless (scopeAvailableOriginalProducts zero == available
      && [originalGroups value | value <- scopeProducts zero
        , (originalUnit value,originalModule value) == owner] == [[]]) $
    fail "real selected-zero scope lost full availability or promoted native roots"
  refused "descriptor-sha" (replaceNativeField 7 (\case
      TList [certificate,_] -> pure (TList [certificate,TString (T.replicate 64 "0")])
      _ -> fail "genuine native descriptor has another layout")) fields
  let legacy = [if index == 1 then TString "14" else field | (index,field) <- zip [0::Int ..] fields]
      legacyPath = directory </> "native-census-legacy.scope.cbor"
  BS.writeFile legacyPath (encode (TList legacy))
  readExactScope legacyPath >>= \case
    Left _ -> pure ()
    Right _ -> fail "legacy scope acquired full native census authority"
  -- Recompute the copy's descriptor seal so the HOME-version control reaches
  -- the certificate decoder, not merely the outer file-integrity check.
  legacyCertificate <- case nativeTerm of
    TList (magic:_:rest) -> pure (TList (magic:TInt 4:rest))
    _ -> fail "genuine native certificate has another layout"
  let rejectCertificate label certificate = do
        let certificateCopy = directory </> "native-census-" ++ label ++ ".cert.cbor"
            certificateBytes = encode certificate
        BS.writeFile certificateCopy certificateBytes
        refused label (replaceNativeField 7 (const (pure
          (TList [TString (T.pack certificateCopy),TString (T.pack (digest certificateBytes))])))) fields
  rejectCertificate "certificate-version" legacyCertificate
  changedCanonical <- case nativeTerm of
    TList [magic,version,TBytes header,fragments] -> decode header >>= \case
      TList [nativeOwner,coverage,sources,packages,execution,requirements,TString sha,edges] ->
        let changed = case T.uncons sha of
              Just ('0',rest) -> T.cons '1' rest
              Just (_,rest) -> T.cons '0' rest
              Nothing -> T.replicate 64 "0"
            amended = TList [nativeOwner,coverage,sources,packages,execution,requirements,TString changed,edges]
        in pure (TList [magic,version,TBytes (encode amended),fragments])
      _ -> fail "actual HOME certificate lacks its bound canonical owner"
    _ -> fail "actual HOME certificate lacks a fragment roster"
  rejectCertificate "canonical-owner" changedCanonical
  (BS.writeFile descriptorPath (BS.snoc nativeBytes 0) >> readExactScope (scopeManifestPath scope) >>= \case
      Left _ -> pure ()
      Right _ -> fail "changed issued native certificate retained its descriptor authority")
    `finally` BS.writeFile descriptorPath nativeBytes
  (BS.writeFile descriptorPath (BS.snoc nativeBytes 0) >> revalidateExactScope environment scope >>= \case
      Right () -> pure ()
      Left _ -> fail "captured native census path drift invalidated terminal revalidation")
    `finally` BS.writeFile descriptorPath nativeBytes
  restored <- readExactScope (scopeManifestPath scope) >>= either fail pure
  unless (scopeAvailableOriginalProducts restored == available && scopeProducts restored == scopeProducts scope) $
    fail "restored native certificate changed the retained census or selected roots"

-- A durable package row names a defining interface. Its acquisition
-- path belongs only to the receiving request's package witness.
nativePackageCensusDecoding :: IO ()
nativePackageCensusDecoding = do
  let encode = toStrictByteString . encodeTerm
      seal c = TString (T.replicate 64 c)
      sha = seal "1"
      unit = TString "base"
      name = TString "Data.List"
      row = TList [unit,name,sha]
      other = TList [unit,TString "Data.Maybe",seal "2"]
      symbol k n value = TList [k,n,TString "value",TString value,TNull]
      slot identity = TList [identity,TList [TString "lifted",TInt 0],TNull,TBool False]
      binder = symbol (TString "main") (TString "Decl.K") "k"
      ident = symbol unit name "sort"
      second = symbol unit (TString "Data.Maybe") "maybe"
      package n s identity = TList [TString "package",unit,n,s,identity]
      imports recorded = [package name recorded ident,package (TString "Data.Maybe") (seal "2") second]
      certificate version changeHeader changeLeaf rows recorded =
        let header = TList [TList [TString "main",TString "Decl.K",sha,sha,sha],TString "selected"
              ,TList [],TList rows,TNull,TList [],TNull,TList [TList [TInt 0,TList (imports recorded)]]]
            group = TList [TInt 0,TBytes (BS.replicate 32 7),TList [binder],TList (map slot [ident,second]),TNull]
        in encode (TList [TString "TPHOMEOWNERS",TInt version,TBytes (changeHeader (encode header)),TList [TBytes (changeLeaf (encode group))]])
      decode bytes = Native.decodeOriginalNativeCensusBody (digest bytes) (captureArtifactBytes bytes)
      refused label bytes = (try (decode bytes) :: IO (Either IOException Native.OriginalNativeCensus)) >>= \case
        Left _ -> pure ()
        Right _ -> fail ("native package census accepted " ++ label)
      valid = [row,other]
      withPath = TList [unit,name,TString "/tmp/issue-1/List.hi",sha]
      current rows = certificate 9 id id rows sha
      -- Mutate a single token inside its owning frame. Rebuild every outer
      -- length and file seal so malformed inner bytes reach their own decoder.
      alter from to bytes = case BS.breakSubstring (BS.pack from) bytes of
        (_,suffix) | BS.null suffix -> error "native census test token disappeared"
        (prefix,suffix) -> prefix <> BS.pack to <> BS.drop (length from) suffix
      badHeader change = certificate 9 change id valid sha
      badLeaf change = certificate 9 id change valid sha
  census <- decode (current valid)
  unless ([Native.nativeGlobalImport global | group <- Native.nativeCensusGroupObservations census
      ,global <- Native.nativeGroupGlobals group] ==
      [Native.NativePackageImport "base" "Data.List" (replicate 64 '1') (SymbolIdentity "base" "Data.List" "value" "sort" Nothing)
      ,Native.NativePackageImport "base" "Data.Maybe" (replicate 64 '2') (SymbolIdentity "base" "Data.Maybe" "value" "maybe" Nothing)])
    (fail "durable package row lost its defining owner, seal or binder")
  refused "v8" (certificate 8 id id [withPath,TList [unit,TString "Data.Maybe",TString "/tmp/issue-1/Maybe.hi",seal "2"]] sha)
  refused "noncanonical envelope arity" (alter [0x84] [0x98,4] (current valid))
  refused "noncanonical envelope version" (alter [9] [0x18,9] (current valid))
  refused "noncanonical header arity" (badHeader (alter [0x88] [0x98,8]))
  refused "noncanonical text length" (badHeader (alter [0x64,0x62] [0x78,4,0x62]))
  refused "noncanonical leaf arity" (badLeaf (alter [0x85] [0x98,5]))
  refused "noncanonical binder count" (badLeaf (alter [0x81] [0x98,1]))
  refused "invalid binder UTF-8" (badLeaf (alter [0x61,0x6b] [0x61,0xff]))
  refused "short body digest" (badLeaf (alter [0x58,32,7] [0x58,31]))
  let edgeBytes = BS.unpack . encode . TList
  refused "reordered edges" (badHeader (alter (edgeBytes (imports sha)) (edgeBytes (reverse (imports sha)))))
  refused "noncanonical ordinal" (badLeaf (alter [0] [0x18,0]))
  refused "noncanonical body digest length" (badLeaf (alter [0x58,32] [0x59,0,32]))
  refused "noncanonical boolean" (badLeaf (alter [0xf4] [0xf8,20]))
  refused "noncanonical null" (badLeaf (alter [0xf6] [0xf8,22]))
  refused "ordinal differs from header" (badLeaf (alter [0] [1]))
  refused "truncated envelope" (BS.init (current valid))
  refused "truncated header" (badHeader BS.init)
  refused "truncated leaf" (badLeaf BS.init)
  refused "trailing envelope bytes" (BS.snoc (current valid) 0)
  refused "trailing header bytes" (badHeader (`BS.snoc` 0))
  refused "trailing leaf bytes" (badLeaf (`BS.snoc` 0))
  refused "absent package" (current [other])
  refused "duplicate package" (current (row:valid))
  refused "unordered packages" (current (reverse valid))
  refused "unused package" (current (valid ++ [TList [unit,TString "Data.Set",sha]]))
  refused "absent package seal" (current [TList [unit,name],other])
  refused "acquisition path" (current [withPath,other])
  forM_ [("unit",TList [TString "bad",name,sha]),("module",TList [unit,TString "Bad",sha])
      ,("empty unit",TList [TString "",name,sha]),("empty module",TList [unit,TString "",sha])
      ,("wrong digest",TList [unit,name,seal "3"])] $ \(label,bad) ->
    refused label (current [bad,other])
  forM_ [TNull,seal "0",seal "A",TString "abcd"] $ \bad ->
    refused "invalid matching digests" (certificate 9 id id [TList [unit,name,bad],other] bad)

-- Two versions of one source module share an interface and differ in
-- native backing. Imports may visit them in either order. The header's
-- canonical key order must never determine which carrier an edge uses.
nativeSourceCensusDecoding :: IO ()
nativeSourceCensusDecoding = do
  let encode = toStrictByteString . encodeTerm
      frame = TBytes . encode
      unit = TString "main"
      name = TString "Dep"
      sha x = T.replicate 64 x
      seal = TString . sha
      source version iface body = TList [unit,name,seal version,seal iface,seal body]
      symbol ownerName value = TList [unit,ownerName,TString "value",TString value,TNull]
      binder = symbol name "f"
      imports n version destination = TList [TInt n,TList
        [TList [TString "source",unit,name,version,TInt destination,binder]]]
      leaf n local = frame $ TList [TInt n,TBytes (BS.replicate 32 7)
        ,TList [symbol (TString "Client") local]
        ,TList [TList [binder,TList [TString "lifted",TInt 0],TNull,TBool False]],TNull]
      decode table links fragments = do
        let header = TList [TList [unit,TString "Client",seal "3",seal "4",seal "5"]
              ,TString "selected",TList table,TList [],TNull,TList [],TNull,TList links]
            bytes = encode (TList [TString "TPHOMEOWNERS",TInt 9,frame header,TList fragments])
        Native.decodeOriginalNativeCensusBody (digest bytes) (captureArtifactBytes bytes)
      a = source "1" "4" "5"
      b = source "2" "4" "6"
      sources = [a,b]
      edges = [imports 7 (seal "2") 11,imports 8 (seal "1") 10]
      leaves = [leaf 7 "x",leaf 8 "y"]
      refused label attempt = (try attempt :: IO (Either IOException Native.OriginalNativeCensus)) >>= \case
        Left _ -> pure ()
        Right _ -> fail ("native source census accepted " ++ label)
      owner version iface body = ("main","Dep",T.unpack (sha version),T.unpack (sha iface),T.unpack (sha body))
      target = SymbolIdentity "main" "Dep" "value" "f" Nothing
      expected iface body = [(owner "2" "4" "6",11,target),(owner "1" iface body,10,target)]
  census <- decode sources edges leaves
  unless (Native.nativeCensusSourceRequirements census == expected "4" "5")
    (fail "native Source imports lost their own carrier identities or order")
  [first,second] <- pure (Native.nativeCensusGroupObservations census)
  forM_ [("4","7"),("8","5")] $ \(iface,body) -> do
    changed <- decode [source "1" iface body,b] edges leaves
    [same,different] <- pure (Native.nativeCensusGroupObservations changed)
    unless (Native.nativeCensusSourceRequirements changed == expected iface body
        && first == same && second /= different)
      (fail "an observed Source edge failed to distinguish a changed physical backing")
  forM_ [("missing",[b]),("duplicate",[a,a,b]),("conflicting",[a,source "1" "4" "7",b])
      ,("unordered",[b,a]),("unused",sources ++ [source "3" "4" "8"])] $ \(label,rows) ->
    refused (label ++ " carrier") (decode rows edges leaves)
  refused "unversioned import" (decode sources [imports 7 TNull 11,imports 8 (seal "1") 10] leaves)
  refused "reordered fragment leaves" (decode sources edges (reverse leaves))

-- Decoder-only DATA exercises the complete pair, without issuing scope authority.
nativeOriginalBindingCensusDecoding :: IO ()
nativeOriginalBindingCensusDecoding = do
  let seal = TString (T.replicate 64 "1")
      symbol name occurrence = TList [TString "main",TString name,TString "value",TString occurrence,TNull]
      binding a b = TList [TBytes (BS.replicate 32 a),TBytes (BS.replicate 32 b)]
      owner = [TString "original-binding",TString "main",TString "Decl.J",binding 1 2,binding 3 4]
      frame = TBytes . toStrictByteString . encodeTerm
      header fields = TList
        [TList [TString "main",TString "Decl.K",seal,seal,seal],TString "selected"
        ,TList [],TList [],TNull,TList [],TNull,TList [TList [TInt 0,TList [TList fields]]]]
      group = TList [TInt 0,TBytes (BS.replicate 32 7),TList [symbol "Decl.K" "k"]
        ,TList [TList [symbol "Decl.J" "j",TList [TString "lifted",TInt 0],TNull,TBool False]],TNull]
      certificate magic version fields groups = toStrictByteString $ encodeTerm $ TList
        [TString magic,TInt version,frame (header fields),TList (map frame groups)]
      decodeBytes' bytes = Native.decodeOriginalNativeCensusBody (digest bytes) (captureArtifactBytes bytes)
      decode fields = decodeBytes' (certificate "TPHOMEOWNERS" 9 fields [group])
      observed census = [Native.nativeGlobalImport global
        | group <- Native.nativeCensusGroupObservations census, global <- Native.nativeGroupGlobals group]
      refused fields = do
        result <- try (decode fields) :: IO (Either IOException Native.OriginalNativeCensus)
        case result of
          Left _ -> pure ()
          Right _ -> fail "malformed original binding census was accepted"
  census <- decode owner
  when (Native.nativeCensusIsComplete census)
    (fail "selected groups gave complete native coverage")
  forM_ [ certificate "NOT_HOME_OWNERS" 9 owner [group]
        , certificate "TPHOMEOWNERS" 8 owner [group]
        , certificate "TPHOMEOWNERS" 7 owner [group]
        , certificate "TPHOMEOWNERS" 6 owner [group]
        , certificate "TPHOMEOWNERS" 9 owner []
        , certificate "TPHOMEOWNERS" 9 owner [group,group]
        ] $ \bytes -> do
    result <- try (decodeBytes' bytes) :: IO (Either IOException Native.OriginalNativeCensus)
    case result of
      Left _ -> pure ()
      Right _ -> fail "malformed HOME fragment envelope was accepted"
  unless (observed census == [Native.NativeOriginalBindingImport "main" "Decl.J"
      (BS.replicate 32 1,BS.replicate 32 2) (BS.replicate 32 3,BS.replicate 32 4)]) $
    fail "native original binding decoder discarded an artifact or selection"
  forM_ [3,4] $ \index -> forM_ [0,1] $ \field -> do
    let change value = [if i == index then TList
          [if j == field then value else part | (j,part) <- zip [0::Int ..] parts] else part
          | (i,part) <- zip [0::Int ..] owner
          , let parts = case part of TList values -> values; _ -> []]
    forM_ [TBytes (BS.replicate 31 1),TBytes (BS.replicate 33 1),seal,TNull] (refused . change)
    changed <- decode (change (TBytes (BS.replicate 32 9)))
    unless (observed changed /= observed census) $
      fail "native original binding decoder erased a historical selection distinction"
  refused (take 4 owner)
  refused (owner ++ [TNull])
  forM_ [3,4] $ \index -> forM_ [TList [],TList [TBytes (BS.replicate 32 1)]
      ,TList [TBytes (BS.replicate 32 1),TBytes (BS.replicate 32 2),TNull]] $ \pair ->
    refused [if i == index then pair else part | (i,part) <- zip [0::Int ..] owner]
  refused [TString "original-binding",TString "other",TString "Decl.J",binding 1 2,binding 3 4]
  refused [TString "original-binding",TString "main",TString "Decl.X",binding 1 2,binding 3 4]

nativeOriginalResolutionScopeAdmission :: IO ()
nativeOriginalResolutionScopeAdmission = withScratch $ \work -> do
  path <- writeOriginalResolutionScopeCodecFixture work StandardResolution
  (scope,fixture) <- readScopeCodecFixture path
  original <- BS.readFile path
  unless (toStrictByteString (encodeTerm (scopeCodecTerm fixture)) == original) $
    fail "unmodified issued resolution scope did not decode and reencode identically"
  fields <- case scopeCodecField ScopeCodecOriginalResolutions fixture of
    TList [TList values] | length values == 13 -> pure values
    _ -> fail "issued resolution fixture lacks its unique complete Original binding row"
  observations <- either fail pure (scopeAvailableNativeGroupObservations scope)
  let references = [(product,group,index,global)
        | (product,groups) <- observations, group <- groups
        , (index,global) <- zip [0..] (Native.nativeGroupGlobals group)
        , Native.NativeOriginalBindingImport{} <- [Native.nativeGlobalImport global]]
  (parent,group,index,global) <- case references of
    [reference] -> pure reference
    _ -> fail "issued resolution fixture lacks its unique authenticated Original use"
  target@(unit,name,version,ordinal) <- either fail pure
    (scopeNativeOriginalResolution scope (originalCarrier parent) (Native.nativeGroupOrdinal group) index global)
  unless (originalModule parent == "OverlayParent" && Native.nativeGroupOrdinal group == 13
      && index == 1 && name == "OverlayChild" && ordinal == 7
      && any (\product -> originalUnit product == unit && originalModule product == name
        && originalVersion product == version && any (\entry -> originalOrdinal entry == ordinal
          && Native.nativeGlobalIdentity global `elem` originalBinders entry) (originalGroups product))
          (scopeAvailableOriginalProducts scope)) $
    fail ("issued Original resolution lost its exact parent or child group: " ++ show target)
  let rows values = replaceScopeCodecField ScopeCodecOriginalResolutions (TList values) fixture
      row values = rows [TList values]
      change position value = [if i == position then value else field | (i,field) <- zip [0::Int ..] fields]
      readChanged label changed = do
        let candidate = work </> (label ++ ".scope.cbor")
        BS.writeFile candidate (toStrictByteString (encodeTerm (scopeCodecTerm changed)))
        readExactScope candidate
      refused label expected changed = readChanged label changed >>= \case
        Left reason | expected `isInfixOf` reason -> pure ()
        Left reason -> fail (label ++ " reached another refusal: " ++ reason)
        Right _ -> fail (label ++ " changed an authenticated Original resolution")
      changedDigest (TString value) = TString $ case T.uncons value of
        Just ('0',rest) -> T.cons '1' rest
        Just (_,rest) -> T.cons '0' rest
        Nothing -> T.replicate 64 "1"
      changedDigest other = other
      changedIndex (TInt value) = TInt (value + 1)
      changedIndex (TInteger value) = TInteger (value + 1)
      changedIndex _ = TInteger 4294967296
  zeroRoots <- case scopeCodecField ScopeCodecNativeProducts fixture of
    TList entries -> pure $ replaceScopeCodecField ScopeCodecNativeProducts (TList
      [case entry of
        TList values -> TList [if i == 6 then TList [] else value | (i,value) <- zip [0::Int ..] values]
        _ -> entry | entry <- entries]) fixture
    _ -> fail "issued resolution scope lacks native products"
  noRoots <- readChanged "available-without-executable-roots" zeroRoots >>= either fail pure
  noRootObservations <- either fail pure (scopeAvailableNativeGroupObservations noRoots)
  unless (all (null . originalGroups) (scopeProducts noRoots) && noRootObservations == observations) $
    fail "removing executable roots changed available Original dependency observations"
  case fields !! 12 of
    TBytes artifact | BS.length artifact == 32 -> do
      refused "source-artifact" "available census observations"
        (row (change 12 (TBytes (BS.map (`xor` 1) artifact))))
      refused "source-artifact-width" "invalid Original artifact"
        (row (change 12 (TBytes (BS.drop 1 artifact))))
    _ -> fail "native resolution has no exact source artifact"
  refused "missing-resolution" "available census observations" (rows [])
  refused "duplicate-resolution" "duplicate native Original resolution" (rows [TList fields,TList fields])
  refused "conflicting-resolution" "duplicate native Original resolution"
    (rows [TList fields,TList (change 11 (changedIndex (fields !! 11)))])
  refused "extra-resolution" "available census observations"
    (rows [TList fields,TList (change 4 (changedIndex (fields !! 4)))])
  refused "filtered-global-index" "available census observations" (row (change 4 (TInt 0)))
  forM_ [(0,TString "foreign"),(1,TString "Foreign"),(2,changedDigest (fields !! 2))
      ,(3,changedIndex (fields !! 3)),(4,changedIndex (fields !! 4))] $ \(position,value) ->
    refused ("source-coordinate-" ++ show position) "available census observations" (row (change position value))
  forM_ [7,8] $ \position -> do
    pair <- case fields !! position of
      TList values | length values == 2 -> pure values
      _ -> fail "issued resolution fixture lost its artifact/selection pair"
    forM_ [0,1] $ \component -> do
      bytes <- case pair !! component of
        TBytes bytes | BS.length bytes == 32 -> pure bytes
        _ -> fail "issued resolution pair lacks a 32-byte digest"
      let replace value = TList [if i == component then value else field | (i,field) <- zip [0::Int ..] pair]
          changed = BS.cons (BS.head bytes `xor` 1) (BS.tail bytes)
          label = "exact-pair-" ++ show (position,component)
      refused label "exact binding pairs or binder" (row (change position (replace (TBytes changed))))
      refused (label ++ "-width") "binding digest width" (row (change position (replace (TBytes (BS.take 31 bytes)))))
    refused ("pair-arity-" ++ show position) "invalid exact scope row" (row (change position (TList (pair ++ [TNull]))))
  forM_ [(5,TString "foreign"),(6,TString "Foreign")] $ \(position,value) ->
    refused ("target-owner-" ++ show position) "exact binding pairs or binder" (row (change position value))
  binder <- case fields !! 9 of
    TList [a,b,c,_,e] -> pure (TList [a,b,c,TString "foreign",e])
    _ -> fail "issued resolution fixture lost its exact binder"
  refused "binder" "exact binding pairs or binder" (row (change 9 binder))
  refused "target-version" "target lacks its admitted census" (row (change 10 (changedDigest (fields !! 10))))
  refused "target-ordinal" "exact available group binder" (row (change 11 (changedIndex (fields !! 11))))
  forM_ [3,4,11] $ \position ->
    refused ("index-overflow-" ++ show position) "index exceeds u32" (row (change position (TInteger 4294967296)))
  refused "old-scope-version" "unsupported exact scope"
    (replaceScopeCodecField ScopeCodecVersion (TString "18") fixture)
  let withGroups owner ordinals = withGroupsIn owner ordinals fixture
      withGroupsIn owner ordinals base = case scopeCodecField ScopeCodecNativeProducts base of
        TList entries -> replaceScopeCodecField ScopeCodecNativeProducts (TList
          [case entry of
            TList values@(TString u:TString m:_) | (T.unpack u,T.unpack m) == owner -> TList
              [case i of 6 -> TList []; 8 -> TList [TString "issued-groups",TList (map TInt ordinals)]; _ -> value
                | (i,value) <- zip [0::Int ..] values]
            _ -> entry | entry <- entries]) base
        _ -> base
  -- Availability, not execution, defines the edges to check. The parent
  -- still needs both children even with an empty executable selection.
  refused "unavailable-target" "exact available group binder" (withGroupsIn (unit,name) [11] zeroRoots)
  refused "unavailable-source-target" "sealed destination group" (withGroupsIn (unit,name) [7] zeroRoots)
  let unavailableParent = replaceScopeCodecField ScopeCodecOriginalResolutions (TList [])
        (withGroups (originalUnit parent,originalModule parent) [])
  -- The identical parent bytes with no grant contribute no edges.
  narrowed <- readChanged "unavailable-source" (withGroupsIn (unit,name) [] unavailableParent) >>= either fail pure
  narrowedGroups <- either fail pure (scopeAvailableNativeGroupObservations narrowed)
  unless (all (\(product,groups) -> originalModule product /= originalModule parent || null groups) narrowedGroups) $
    fail "unavailable source retained native dependency observations"

  -- The raw Source edge needs child group 11, while the unchanged exact
  -- Original-binding row resolves to group 7. Neither group selects a Name.
  (child,childGroups) <- case filter ((== name) . originalModule . fst) observations of
    [observed] -> pure observed
    _ -> fail "issued Original fixture lacks its child census"
  let rawChildImports = [(originalCarrier child,Native.nativeGroupOrdinal entry,binder)
        | entry <- childGroups, Native.nativeGroupOrdinal entry == 11, binder <- Native.nativeGroupBinders entry]
      directSources = scopeNativeSourceRequirements noRoots
      withheldSources = scopeNativeSourceRequirements narrowed
  unless (not (null rawChildImports) && directSources == rawChildImports && null withheldSources) $
    fail "direct Source requirements did not follow exact availability"
  let isChild (TList (TString u:TString m:_)) = (T.unpack u,T.unpack m) == (unit,name)
      isChild _ = False
      withoutChild role base = case scopeCodecField role base of
        TList entries -> replaceScopeCodecField role (TList (filter (not . isChild) entries)) base
        _ -> error "native fixture lost its owner table"
  childDescriptor <- case scopeCodecField ScopeCodecNativeProducts fixture of
    TList entries -> case [fields | entry@(TList fields) <- entries, isChild entry] of
      [[u,m,v,iface,body,_,_,census,_,_,_]] -> pure [u,m,v,iface,body,census]
      _ -> fail "genuine child lacks its unique native descriptor"
    _ -> fail "issued Original fixture lost its product table"
  childArtifact <- case Native.nativeGlobalImport global of
    Native.NativeOriginalBindingImport _ _ _ (artifact,_) -> pure artifact
    _ -> fail "issued parent lost its Original binding"
  let withArtifact artifact descriptor ordinals = replaceScopeCodecField ScopeCodecHistoricalGroups
        (TList [TList (descriptor ++ [TList (map TInt ordinals),TBytes artifact])])
      withHistorical = withArtifact childArtifact
      historical descriptor ordinals = withHistorical descriptor ordinals . withoutChild ScopeCodecNativeProducts
      offered = historical childDescriptor [7,11] zeroRoots
      noType = withoutChild ScopeCodecInterfaces offered
      childOwner = (unit,name)
  unless (map Native.nativeGroupOrdinal childGroups == [7,11]
      && childOwner `notElem` concat [owner : imports | (owner,imports) <- scopeLexical scope]) $
    fail "historical fixture must supply the actual two issued groups without a lexical grant"
  let otherProducts = filter ((/= name) . originalModule)
  forM_ [(True,offered),(False,noType)] $ \(retainsType,variant) -> do
    let label = if retainsType then "historical-with-type" else "historical-without-type"
        raw = originalProductPath child
        held = work </> "outside-the-historical-projection.native"
    historicalScope <- bracket (renameFile raw held) (const (renameFile held raw)) $ \_ ->
      readChanged label variant >>= either fail pure
    continued <- extendExactScopeGeneration historicalScope [] [] >>= either fail pure
    forM_ [historicalScope,continued] $ \selected -> do
      direct <- either fail pure (scopeAvailableNativeGroupObservations selected)
      resolved <- either fail pure
        (scopeNativeOriginalResolution selected (originalCarrier parent) (Native.nativeGroupOrdinal group) index global)
      let typeOwners = [(exactUnit iface,exactModule iface) | (iface,_,_) <- scopeInterfaces selected]
      unless (scopeNativeSourceRequirements selected == directSources) $
        fail "historical projection lost the parent-issued physical Source dependency"
      unless (resolved == target && scopeHistoricalNativeGroups selected == [(originalCarrier child,childGroups)]
          && direct == filter ((/= name) . originalModule . fst) noRootObservations
          && scopeProducts selected == otherProducts (scopeProducts noRoots)
          && scopeRecipeOriginals selected == otherProducts (scopeRecipeOriginals noRoots)
          && scopeLexical selected == scopeLexical scope
          && (childOwner `elem` typeOwners) == retainsType) $
        fail "historical witnesses changed their exact destinations or acquired a direct grant"
  splitScope <- readChanged "historical-disjoint-same-version"
    (withHistorical childDescriptor [11] (withGroups childOwner [7])) >>= either fail pure
  splitDirect <- either fail pure (scopeAvailableNativeGroupObservations splitScope)
  unless ([map Native.nativeGroupOrdinal groups | (product,groups) <- splitDirect, originalModule product == name] == [[7]]
      && [(owner,map Native.nativeGroupOrdinal groups) | (owner,groups) <- scopeHistoricalNativeGroups splitScope]
        == [(originalCarrier child,[11])]) $
    fail "disjoint direct and historical ordinals of the same carrier lost their separate grants"
  refused "historical-artifact" "differs from its historical Original artifact"
    (withArtifact (BS.map (`xor` 1) childArtifact) childDescriptor [7,11] (withoutChild ScopeCodecNativeProducts fixture))
  refused "short-historical-artifact" "invalid Original artifact"
    (withArtifact (BS.drop 1 childArtifact) childDescriptor [7,11] (withoutChild ScopeCodecNativeProducts fixture))
  -- A second valid-looking delivery of exactly the same physical groups
  -- cannot authorize a missing target or inherit somebody else's edge.
  let another = BS.map (`xor` 1) childArtifact
  refused "historical-alternate-withheld" "exact available group binder"
    (withArtifact another childDescriptor [7,11] (withGroups childOwner []))
  let alias id_ ordinals = TList (childDescriptor ++ [TList (map TInt ordinals),TBytes id_])
      alternatives ordinal = replaceScopeCodecField ScopeCodecHistoricalGroups (TList
        [alias childArtifact [7,11],alias another [ordinal]]) offered
  -- The issued Original edge chooses 7 by artifact. The separate Source
  -- edge only names physical group 11 and cannot settle competing grants.
  refused "historical-unreached-alias" "exceed the reached" (alternatives 7)
  refused "historical-ambiguous-source" "ambiguous destination artifacts" (alternatives 11)
  refused "historical-overlap" "historical native groups overlap the direct selection"
    (withHistorical childDescriptor [11] zeroRoots)
  refused "historical-missing-source" "sealed destination group" (historical childDescriptor [7] fixture)
  refused "historical-missing-original" "exact available group binder" (historical childDescriptor [11] fixture)
  refused "historical-unissued-ordinal" "absent from its authenticated census" (historical childDescriptor [7,12] fixture)
  refused "historical-orphan" "exceed the reached" (historical childDescriptor [7,11] unavailableParent)
  let wrongBody = take 4 childDescriptor ++ [changedDigest (childDescriptor !! 4)] ++ drop 5 childDescriptor
  refused "historical-wrong-body" "census differs from its exact carrier" (historical wrongBody [7,11] fixture)

  historicalOriginalResolutionAlternatives work

-- Both prior versions stay reachable via independently issued Source imports.
-- The Original artifact distinguishes their otherwise identical binder and ordinal.
historicalOriginalResolutionAlternatives :: FilePath -> IO ()
historicalOriginalResolutionAlternatives work = do
  let items field fixture = case scopeCodecField field fixture of
        TList rows -> pure rows
        _ -> fail "issued history fixture lost its owner table"
      childRow (TList (_:TString "OverlayChild":_)) = True
      childRow _ = False
      history which = do
        path <- writeOriginalResolutionScopeCodecFixture work which
        (scope,fixture) <- readScopeCodecFixture path
        interfaces <- items ScopeCodecInterfaces fixture
        products <- items ScopeCodecNativeProducts fixture
        resolutions <- items ScopeCodecOriginalResolutions fixture
        case (filter childRow products,resolutions) of
          ([TList [u,m,v,iface,native,_,_,census,_,_,_]],[TList row])
            | [_,_,_,_,_,_,_,_,TList [artifact,_],_,version,TInt 7,_] <- row
            , version == v -> do
              child <- case filter ((== "OverlayChild") . originalModule) (scopeProducts scope) of
                [product] -> pure (originalCarrier product)
                _ -> fail "issued history lacks its child Original"
              let group = TList [u,m,v,iface,native,census,TList [TInt 7],artifact]
              pure (fixture,filter (not . childRow) interfaces,filter (not . childRow) products,row,group,child)
          _ -> fail "issued history lacks its unique Original binding"
  (fixture,ifaceA,parentsA,rowA,groupsA,childA) <- history FirstHistory
  (_,ifaceB,parentsB,rowB,groupsB,childB) <- history SecondHistory
  let (_,_,versionA,ifaceSealA,nativeA) = childA
      (_,_,versionB,ifaceSealB,nativeB) = childB
      joined rows = replaceScopeCodecField ScopeCodecOriginalResolutions (TList (map TList rows))
        $ replaceScopeCodecField ScopeCodecHistoricalGroups (TList [groupsA,groupsB])
        $ replaceScopeCodecField ScopeCodecNativeProducts (TList (parentsA ++ parentsB))
        $ replaceScopeCodecField ScopeCodecInterfaces (TList (ifaceA ++ ifaceB)) fixture
      admit label rows = do
        let path = work </> label
        BS.writeFile path (toStrictByteString (encodeTerm (scopeCodecTerm (joined rows))))
        readExactScope path
  unless (ifaceSealA == ifaceSealB && versionA /= versionB && nativeA /= nativeB
      && rowA !! 9 == rowB !! 9 && rowA !! 8 /= rowB !! 8) $
    fail "historical inputs must have one binder and interface, with two physical bodies and Original bindings"
  scope <- admit "valid-historical-originals.cbor" [rowA,rowB] >>= either fail pure
  let sources = scopeNativeSourceRequirements scope
      admitted = [(owner,Native.nativeGroupOrdinal group,binder)
        | (owner,groups) <- scopeHistoricalNativeGroups scope, group <- groups
        , binder <- Native.nativeGroupBinders group]
  unless (length admitted == 2 && Set.fromList sources == Set.fromList admitted
      && Set.fromList [(owner,ordinal) | (owner,ordinal,_) <- admitted] == Set.fromList [(childA,7),(childB,7)]) $
    fail "each direct parent must independently reach its own historical physical child group"
  case splitAt 10 rowA of
    (unchanged,[_version,ordinal,source]) ->
      admit "inconsistent-historical-destination.cbor" [unchanged ++ [TString (T.pack versionB),ordinal,source],rowB] >>= \case
        Left reason | "differs from its historical Original artifact" `isInfixOf` reason -> pure ()
        other -> fail ("changed Original destination must fail artifact correspondence: " ++ show (fmap (const ()) other))
    _ -> fail "issued Original resolution changed its wire shape"

-- A matching graph must avoid demanding the fresh encoding. Changes to an
-- edge or to site metadata remain visible even under an identical interface.
supportEncodingRetention :: IO ()
supportEncodingRetention = do
  owner <- newExactInputOwner
  let hold = reuseSupportEncoding (Just owner)
      inputs source iface dependency target sites =
        [(("main","A",source,iface,[("main","B",dependency)]),
          [(0,[NativeInputRow (SymbolIdentity "main" "B" "value" "f" Nothing)
              LiftedRefRep Nothing GuaranteedEvaluated (SourceOwner "main" "B" Nothing target)],sites)])]
      key = inputs "source" "iface" "seal"
      initial = key 0 Nothing
      original = captureArtifactBytes "first"
      changed = captureArtifactBytes "later"
      allowance = optionalInputByteLimit (exactInputRetentionLimits owner)
      require label expected action = do
        actual <- action
        unless (actual == expected) (fail ("support encoding retention: " ++ label))
  require "cold" (False,original) (hold initial original)
  (_,charged,_) <- moduleRowRetention owner
  unless (charged > toInteger (BS.length (artifactBytes original)) && charged <= allowance)
    (fail "support encoding omitted key charge")
  require "hit" (True,original) (hold initial (error "fresh encoding demanded on hit"))
  forM_ [inputs "changed" "iface" "seal", inputs "source" "changed" "seal",
      inputs "source" "iface" "changed"] $ \altered -> do
    require "changed module evidence" (False,changed) (hold (altered 0 Nothing) changed)
    require "restored module evidence" (False,original) (hold initial original)
  require "changed edge" (False,changed) (hold (key 1 Nothing) changed)
  require "changed metadata" (False,original) (hold (key 1 (Just "site")) original)
  require "replacement" (False,original) (hold initial original)
  commitWorldInputRetention owner emptyWorldPayloads allowance (pure ())
  require "eviction" (False,changed) (hold initial changed)
  require "zero residual" (False,changed) (hold initial changed)
  require "released charge" (0,0,0) (moduleRowRetention owner)

originalProjectionProducts :: IO ()
originalProjectionProducts = withScratch $ \work ->
  withRootedCompilerEnvironment work $ withQuietStdout $
    withResidentCompilerScopes [work] $ \runScope -> runScope (pure ()) $ \compiler -> do
      args <- case workerRequestFromArgv (workerArgv
          [Input (work </> "ProjectionConsumer.hs"),Include work,Target "usesGood",OutputDir work]) of
        Right (Just request) -> pure request
        other -> fail ("invalid original product projection request: " ++ show other)
      (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest args) >=> finishCompletion) $
        originalProjectionProductsWithRequest compiler work

originalProjectionProductsWithRequest :: CompilerScope -> FilePath -> BoundCompilerRequest -> IO ()
originalProjectionProductsWithRequest compiler work request = do
  originalGraphClosureProperties
  supportEncodingRetention
  let identity :: String -> String -> String -> SymbolIdentity
      identity unit moduleName' occurrence =
        SymbolIdentity (T.pack unit) (T.pack moduleName') (T.pack "value") (T.pack occurrence) Nothing
      owners :: Map.Map SymbolIdentity (String, Word32)
      dependencies :: Map.Map (String, Word32) (Set.Set SymbolIdentity)
      unavailable = identity "main" "A" "unavailable"
      middle = identity "main" "B" "middle"
      terminal = identity "main" "C" "terminal"
      unrelated = identity "main" "D" "unrelated"
      cycleA = identity "main" "E" "cycleA"
      cycleB = identity "main" "F" "cycleB"
      external = identity "main" "Unavailable" "missing"
      stranded = identity "main" "G" "stranded"
      strandedDependent = identity "main" "H" "strandedDependent"
      siblingGood = identity "main" "A" "siblingGood"
      siblingConsumer = identity "main" "I" "siblingConsumer"
      owners = Map.fromList
        [(unavailable, ("A", 0)), (middle, ("B", 3)),
         (terminal, ("C", 7)), (unrelated, ("D", 2)),
         (cycleA, ("E", 1)), (cycleB, ("F", 4)),
         (stranded, ("G", 5)), (strandedDependent, ("H", 6)),
         (siblingGood, ("A", 1)), (siblingConsumer, ("I", 8))]
      dependencies = Map.fromList
        [ (("B", 3), Set.singleton unavailable)
        , (("C", 7), Set.singleton middle)
        , (("E", 1), Set.singleton cycleB)
        , (("F", 4), Set.singleton cycleA)
        , (("G", 5), Set.singleton external)
        , (("H", 6), Set.singleton stranded)
        , (("A", 1), Set.empty)
        , (("I", 8), Set.singleton siblingGood)
        , (("D", 2), Set.empty) ]
      blocked = closeUnavailableOriginalGroups dependencies owners
        (Set.fromList [unavailable, cycleA, external])
      rejectedModules = closeUnavailableOriginalModules dependencies owners blocked
  unless (blocked == Set.fromList
      [("A", 0), ("B", 3), ("C", 7), ("E", 1), ("F", 4), ("G", 5), ("H", 6)]) $
    fail "original product closure did not handle cross-module chains, cycles and unrelated groups"
  unless (rejectedModules == Set.fromList ["A", "B", "C", "E", "F", "G", "H", "I"]) $
    fail "module-level rejection did not cover sibling binders and their dependants"
  writeFile (work </> "ProjectionUnavailableProvider.hs") $ unlines
    ["module ProjectionUnavailableProvider (missing) where", "{-# NOINLINE missing #-}", "missing :: Int -> Int", "missing x = if x == 0 then 7 else missing (x - 1)"]
  writeFile (work </> "ProjectionOwner.hs") $ unlines
    [ "module ProjectionOwner (bad, good, packageful, packagefree) where"
    , "import ProjectionUnavailableProvider"
    , "{-# NOINLINE bad #-}", "bad :: Int -> Int", "bad x = missing x + 1"
    , "{-# NOINLINE good #-}", "good :: Int -> Int", "good x = if x == 0 then 42 else good (x - 1)"
    , "{-# NOINLINE packageful #-}", "packageful :: Int -> Int"
    , "packageful x = length (show x) + length (reverse (show x))"
    , "{-# NOINLINE packagefree #-}", "packagefree :: Int", "packagefree = 7" ]
  writeFile (work </> "ProjectionIndependent.hs") $ unlines
    ["module ProjectionIndependent (safe) where", "safe :: Int", "safe = 1"]
  writeFile (work </> "ProjectionConsumer.hs") $ unlines
    [ "{-# OPTIONS_GHC -Wno-unused-imports #-}"
    , "module ProjectionConsumer (usesGood, auxiliary) where"
    , "import ProjectionOwner", "import ProjectionIndependent"
    , "usesGood :: Int -> Int", "usesGood x = good x + 1"
    , "{-# NOINLINE auxiliary #-}", "auxiliary :: Int -> String", "auxiliary = show" ]
  -- The low-level projection oracle owns a separate actual compiler result;
  -- request handles never expose their environment to this test.
  paired <- scopedCompile compiler (PreparedProducts Nothing) Set.empty CertifyHomeProductsCompile
    Nothing (work </> "ProjectionConsumer.hs") [work] Nothing
  completion <- compilePreparedRequest request (PreparedCompilationProducts Nothing) Set.empty CertifyHomeProductsCompile
    Nothing (work </> "ProjectionConsumer.hs")
  let findPrepared name = case [prepared | prepared <- pprModules paired
        , moduleNameString (moduleName (pmModule prepared)) == name] of
          [prepared] -> pure prepared
          _ -> fail ("cross-module projection fixture lacks " ++ name)
      findBinder prepared occurrence = case [identity | (binding, _) <- pmBindings prepared
          , binder <- topBinders binding, let identity = preparedRootIdentity binder
          , symbolOccurrence identity == T.pack occurrence] of
        [identity] -> pure identity
        _ -> fail ("cross-module projection fixture lacks binder " ++ occurrence)
  consumer <- findPrepared "ProjectionConsumer"
  ownerModule <- findPrepared "ProjectionOwner"
  provider <- findPrepared "ProjectionUnavailableProvider"
  independent <- findPrepared "ProjectionIndependent"
  known <- findBinder ownerModule "good"
  ownerBinders <- Set.fromList <$> either (fail . show) pure (preparedTopIdentities [ownerModule])
  providerBinders <- Set.fromList <$> either (fail . show) pure (preparedTopIdentities [provider])
  safe <- findBinder independent "safe"
  let pairedEnv = prHscEnv (pprPipelineResult paired)
      pairedInterfaces = pprProductInterfaces paired
      pairedContext = ProjectionContext "test" "matched"
        (TargetDescriptor X86_64 LittleEndian 64 64 "sysv64" []) Map.empty Map.empty
        known [] Nothing Nothing Nothing Nothing
      consumerOutcome externalBinders = lookup (pmModule consumer)
        (preparedModuleProductOutcomes (projectOriginalHomeModuleProducts (pprNativeInputBasis paired) pairedEnv
          pairedInterfaces pairedContext externalBinders [consumer]))
  case consumerOutcome mempty of
    Just (Left (UnavailableOriginalHomeDependencies missing))
      | not (null missing), all (`Set.member` ownerBinders) missing -> pure ()
    other -> fail ("unowned home dependency did not fail closed: " ++ show other)
  forM_ [("exact", ownerBinders), ("candidate", ownerBinders)] $
      \(ownerKind, admittedBinders) ->
        case consumerOutcome admittedBinders of
          Just (Right groups) | not (null groups) -> pure ()
          other -> fail (ownerKind ++ " owner did not preserve its dependent product: " ++ show other)
  let incompleteModules = filter ((/= pmModule provider) . pmModule) (pprModules paired)
      incompleteProductContext =
        projectOriginalHomeModuleProducts (pprNativeInputBasis paired) pairedEnv pairedInterfaces pairedContext mempty incompleteModules
      incompleteProducts = preparedModuleProductOutcomes incompleteProductContext
      availableOf productContext = Set.fromList
        [binder | (_,Right groups) <- preparedModuleProductOutcomes productContext
          , group <- groups, binder <- projectedBinders group]
      incompleteBinders = availableOf incompleteProductContext
      moduleOutcome prepared = lookup (pmModule prepared) incompleteProducts
      rejectedByMissing prepared = case moduleOutcome prepared of
        Just (Left (UnavailableOriginalHomeDependencies identities)) -> any (`Set.member` providerBinders) identities
        _ -> False
      safeOutcome = moduleOutcome independent
  unless (rejectedByMissing ownerModule && rejectedByMissing consumer
      && case safeOutcome of Just (Right groups) -> not (null groups); _ -> False) $
    fail "unavailable module sibling did not reject its consumers while preserving an independent owner"
  let safeContext = pairedContext { projectionEntry = safe }
  safeProgram <- either (fail . show) pure (projectPreparedTarget safeContext [independent])
  unless (requireOriginalExecutableGlobals pairedEnv incompleteBinders
      (programGlobals safeProgram) == Right ()) $
    fail "unselected unavailable home owner rejected an independent executable"
  siblingProgram <- either (fail . show) pure (projectPreparedTarget pairedContext [ownerModule])
  unless (requireOriginalExecutableGlobals pairedEnv incompleteBinders
      (programGlobals siblingProgram) == Right ()) $
    fail "a withdrawn module's independent root acquired its sibling's unavailable HOME dependency"
  bad <- findBinder ownerModule "bad"
  badProgram <- either (fail . show) pure
    (projectPreparedTarget (pairedContext {projectionEntry = bad}) [ownerModule])
  let demanded = Set.fromList
        [globalIdentity global | global <- programGlobals badProgram
          , globalIdentity global `Set.member` providerBinders]
  unless (not (Set.null demanded)) $
    fail "final executable availability control lost its genuine missing-provider demand"
  case requireOriginalExecutableGlobals pairedEnv incompleteBinders
      (programGlobals badProgram) of
    Left (UnavailableOriginalHomeDependencies missing)
      | Set.fromList missing == demanded -> pure ()
    other -> fail ("final emitted home demand lost its typed unavailable outcome: " ++ show other)
  unless (requireOriginalExecutableGlobals pairedEnv (Set.union providerBinders incompleteBinders)
      (programGlobals badProgram) == Right ()) $
    fail "native original binding census did not satisfy the emitted home demand"
  let completeProducts = projectOriginalHomeModuleProducts (pprNativeInputBasis paired) pairedEnv pairedInterfaces
        pairedContext mempty (pprModules paired)
  unless (requireOriginalExecutableGlobals pairedEnv (availableOf completeProducts)
      (programGlobals badProgram) == Right ()) $
    fail "successfully projected original did not satisfy the emitted home demand"
  -- The compiler issuer supplies the same native originals to projection and
  -- publication. A current support owner becomes a source import, while the
  -- actual entry's whole recursive group remains inline.
  let captureDirectory = work </> "current-original-products"
      entry = SymbolIdentity "main" "ProjectionConsumer" "value" "usesGood" Nothing
      auxiliary = SymbolIdentity "main" "ProjectionConsumer" "value" "auxiliary" Nothing
  createDirectory captureDirectory
  currentInterfaces <- newOriginalInterfaceArtifacts pairedEnv (pprFinalizedModules paired)
    (retainedOriginalInterfaces paired) captureDirectory
  currentContext <- prepareCompilerProjectionContext paired Map.empty (pmModule consumer)
    "usesGood" ["auxiliary"] Nothing
  rawContext <- prepareOriginalProducts (pprNativeInputBasis paired) pairedEnv Nothing pairedInterfaces
    currentContext Set.empty (pprModules paired)
  let requestDirectory = work </> "request-original-products"
  createDirectory requestDirectory
  requestInterfaces <- newPreparedCompilationInterfaceArtifacts completion requestDirectory
  output <- prepareArtifactsWithIntent requestInterfaces ["usesGood"] ["auxiliary"] Map.empty []
  currentProgram <- case output of
    NativeOutputs [artifact] _ -> pure (paProgram artifact)
    _ -> fail "original product projection did not issue its actual native target"
  admittedContext <- admitCurrentOriginalProducts currentInterfaces captureDirectory paired rawContext
  packageTargets <- case output of
    NativeOutputs artifacts _ -> forM artifacts $ \artifact -> maybe
      (fail "guarded projection lost its immutable package target") pure (paPackageTarget artifact)
    _ -> fail "guarded projection changed native intent"
  unless (all (\target -> Set.fromList [entry,auxiliary] `Set.isSubsetOf` packageTargetLocalHomeBindings target) packageTargets) $
    fail "final package target lost its independently captured entry or auxiliary HOME definition"
  let packageCaptures = Map.fromList [(projectedPackageModule group,projectedPackageInterfaceBody group)
        | target <- packageTargets,group <- packageTargetGroups target]
  provenance <- scopedNativeProductProvenance compiler
  issuedContext <- retainPreparedPackageTargets provenance packageTargets packageCaptures admittedContext
  requestCertificate <- case output of
    NativeOutputs artifacts products -> fst <$> writePreparedRequestProducts requestInterfaces (Just products) artifacts
    _ -> fail "request-owned original projection changed output intent"
  issued <- maybe (fail "genuine original issuer did not return its inventory") pure
    (preparedCurrentOriginalInventory issuedContext)
  targetScope <- either (fail . show) pure
    (targetProjectionScope (currentNativeInventory issued) (ExecutableOutputRoots entry [] [auxiliary]))
  requiredScope <- either (fail . show) pure
    (targetProjectionScope (currentNativeInventory issued) (ExecutableOutputRoots entry [auxiliary] []))
  unless (targetOriginalBindings requiredScope == targetOriginalBindings targetScope) $
    fail "a required additional target did not retain its complete current group"
  let absent = entry {symbolOccurrence = "absentInventoryTarget"}
      requireAbsent roots = case targetProjectionScope (currentNativeInventory issued) roots of
        Left (TargetRootWithoutCurrentGroup identity) | identity == absent -> pure ()
        _ -> fail "a missing required output root acquired optional-helper semantics"
  mapM_ requireAbsent [ExecutableOutputRoots absent [] [],ExecutableOutputRoots entry [absent] [],
    DeclarationOutputRoots [entry,absent]]
  optionalScope <- either (fail . show) pure
    (targetProjectionScope (currentNativeInventory issued) (ExecutableOutputRoots entry [] [auxiliary,absent]))
  unless (targetOriginalBindings optionalScope == targetOriginalBindings targetScope) $
    fail "an absent optional generated helper changed the actual target scope"
  let importedNames = targetOriginalBindings targetScope
      importedSymbols = Set.fromList (Map.elems importedNames)
  unless (known `Set.member` importedSymbols && entry `Set.notMember` importedSymbols
      && importedSymbols `Set.isSubsetOf` currentOriginalBinders issued) $
    fail "current original boundary lost supported names or imported its own entry"
  let currentGlobals = [global | global <- programGlobals currentProgram
        , globalIdentity global `Set.member` importedSymbols]
      currentDefinitions = Set.fromList [identity' | group <- programBindings currentProgram
        , TopBinding identity' _ <- case group of
            NonRecursive binding -> [binding]
            Recursive bindings -> bindings]
  unless (any ((== known) . globalIdentity) currentGlobals
      && all ((== Nothing) . globalRequiredGeneration) currentGlobals
      && Set.null (currentDefinitions `Set.intersection` importedSymbols)
      && entry `Set.member` currentDefinitions) $
    fail "target duplicated a current support group or assigned a retained generation"
  currentCertificate <- writeCertifiedProductsKeepingWithOriginals [work] currentInterfaces
    captureDirectory paired (Just issuedContext) [("usesGood",currentProgram)]
  let emittedBinders = Set.fromList [binder | product' <- certifiedOriginalProducts currentCertificate
        , let (_,_,_,groups) = moduleProductInput product'
        , group <- groups, binder <- projectedBinders group]
  -- Compare complete emitted module/group content, not compiler allocation
  -- identity, through the real guarded and independently owned publication paths.
  unless (map moduleProductInput (certifiedOriginalProducts requestCertificate)
      == map moduleProductInput (certifiedOriginalProducts currentCertificate))
    (fail "request-owned publication differs from independently emitted originals")
  unless (emittedBinders == currentOriginalBinders issued) $
    fail "writer changed the compiler-issued original availability boundary"
  emittedInventory <- BS.readFile (captureDirectory </> "module-products.cbor")
  unless (emittedInventory == encodeModuleProducts
      (map moduleProductInput (certifiedOriginalProducts currentCertificate))) $
    fail "retained original group encodings changed the emitted native inventory"
  let emittedOwners = Set.fromList [(unit,owner)
        | product' <- certifiedOriginalProducts currentCertificate
        , let (unit,owner,_,_) = moduleProductInput product']
      packageRows = [TList [TString unit,TString owner,TBytes (encodePackageImports iface facts)]
        | ((unit,owner),_) <- Map.toAscList (Map.fromSet (const ()) emittedOwners)
        , Just admission <- [Map.lookup (T.unpack unit,T.unpack owner)
            (finalizedLocalAdmissions (certifiedFinalizedArtifacts currentCertificate))]
        , let (iface,_,_) = localFinalizedInterface admission
        , Just facts <- [Map.lookup (mkModuleName (T.unpack owner)) (pprPackageImports paired)]]
  unless (length packageRows == Set.size emittedOwners) $
    fail "native package-byte oracle omitted a genuine published owner"
  emittedPackages <- BS.readFile (captureDirectory </> "module-package-imports.cbor")
  unless (emittedPackages == toStrictByteString
      (encodeTerm (TList [TString "TPPKGBUNDLES",TInt 1,TList packageRows]))) $
    fail "native package publication changed original package codec bytes"
  let segmentDirectory = captureDirectory </> "segment-originals"
  let projectedInputs = Map.fromList
        [ ((T.unpack unit,T.unpack name,projectedOriginalOrdinal group)
          , map globalIdentity (projectedGlobals (projectedBody group)))
        | encoding <- certifiedOriginalProducts requestCertificate
        , let (unit,name,_,groups) = moduleProductInput encoding, group <- groups]
      emittedInputs = sum (map (toInteger . length) (Map.elems projectedInputs))
      inputCount = "certified_admitted_inputs"
  (sharedCertificate,observedInputs,_) <- withTiming $ captureDiagnosticsWithCounters [(inputCount,1)] $
    writeCertifiedSegmentProducts [] mempty [work] currentInterfaces segmentDirectory paired issuedContext
  unless (emittedInputs > 0 && capturedDiagnosticCounterValues observedInputs inputCount == Just [emittedInputs]) $
    fail "segment certification did not consume every admitted native input occurrence"
  packageful <- findBinder ownerModule "packageful"
  packagefree <- findBinder ownerModule "packagefree"
  let currentDemand = requiredAdmittedOriginalPackageDemand (currentNativeInventory issued)
      rejectPrior label groups = case validateStagedPriorHomeGroups (Just sharedCertificate) groups of
        Left _ -> pure ()
        Right () -> fail ("prior HOME accepted " ++ label)
  unless (currentDemand Set.empty [] == Right emptyOriginalExternalDemand
      && currentDemand (Set.singleton packageful) [ExternalOriginalReference packageful] == Right emptyOriginalExternalDemand) $
    fail "an unused or retained binder acquired native package dependencies"
  localDemand <- either (fail . show) pure (currentDemand (Set.singleton packageful)
    [CurrentOriginalDefinition packageful])
  unless (not (Set.null (originalExternalHomeGroups localDemand))
      && not (null (originalExternalPackageGlobals localDemand))
      && Map.null (originalExternalPriorHomeGroups localDemand)) $
    fail "retained local definition lost its current group or package dependencies"
  forM_ [packageful {symbolOccurrence="unissuedLocalDefinition"},packageful {symbolModule="UnissuedLocalOwner"}] $ \missing ->
    unless (currentDemand Set.empty [CurrentOriginalDefinition missing] == Left (TargetRootWithoutCurrentGroup missing)) $
      fail "missing current local definition borrowed or ignored prior authority"
  let unissued = packageful {symbolOccurrence="unissuedExternal"}
  unless (currentDemand Set.empty [ExternalOriginalReference unissued]
      == Left (NativeInventoryMissingHomeBinding unissued)) $
    fail "missing HOME import was classified as a package"
  ordinaryFacts <- readCertificateCodecFacts work (captureDirectory </> "certified-products.cbor")
  let certifiedSlots = Map.fromList
        [ ((unit,name,fromIntegral ordinal),
            [identity | reference <- refs, CodecPackageOwner _ _ _ identity <- [codecCertificateOwners ordinaryFacts !! reference]])
        | (unit,name,groups) <- codecCertificateModuleReferences ordinaryFacts, (ordinal,refs) <- groups ]
      selectedSlots symbol = do
        reached <- either (fail . show) pure (currentDemand Set.empty [ExternalOriginalReference symbol])
        let keys = originalExternalHomeGroups reached
            certified = Map.restrictKeys certifiedSlots keys
            actual = Map.fromList [((T.unpack unit,T.unpack name,ordinal),identities)
              | (unit,name,ordinal,identities) <- originalExternalHomeImports reached]
        unless (not (Set.null keys) && Map.keysSet certified == keys
            && Map.filter (not . null) certified == actual
            && Set.toAscList (Set.fromList (concat (Map.elems certified))) == originalExternalPackageGlobals reached) $
          fail "admitted HOME package occurrences differ from the published original certificate"
        pure (Map.mapKeys (\(unit,name,ordinal) -> (T.pack unit,T.pack name,Nothing,ordinal)) certified)
  packagefulGroups <- selectedSlots packageful
  packagefreeGroups <- selectedSlots packagefree
  unless (any (not . null) (Map.elems packagefulGroups) && all null (Map.elems packagefreeGroups)) $
    fail "independent packageful and package-free HOME groups lost their distinct package obligations"
  unless (packageful `notElem` map globalIdentity currentGlobals
      && packagefree `notElem` map globalIdentity currentGlobals) $
    fail "later prior-body controls were already demanded by the initial target"
  either fail pure (validateStagedPriorHomeGroups (Just sharedCertificate) packagefulGroups)
  either fail pure (validateStagedPriorHomeGroups (Just sharedCertificate) packagefreeGroups)
  case validateStagedPriorHomeGroups Nothing packagefulGroups of
    Left _ -> pure ()
    Right () -> fail "prior HOME accepted an absent predecessor"
  rejectPrior "a substituted prior version" (Map.mapKeys
    (\(unit,name,_,ordinal) -> (unit,name,Just "unissued-prior-version",ordinal)) packagefulGroups)
  rejectPrior "an unissued prior ordinal" (Map.mapKeys
    (\(unit,name,version,_) -> (unit,name,version,maxBound)) packagefulGroups)
  rejectPrior "changed direct package imports" (Map.map
    (\identities -> case identities of [] -> []; first : _ -> first : identities) packagefulGroups)
  let reversedPackagefulGroups = Map.map reverse packagefulGroups
  unless (reversedPackagefulGroups /= packagefulGroups) $
    fail "later prior-body fixture lacks distinguishable direct package import order"
  rejectPrior "reordered direct package imports" reversedPackagefulGroups
  rows <- readUnofferedModuleProducts segmentDirectory
  let manifestPath = segmentDirectory </> "module-product-manifest.cbor"
  archiveRows <- readPortableRows (captureDirectory </> "module-products.cbor")
  unless (map snd rows == archiveRows) $
    fail "segment original issuance changed the certified native inventory"
  manifestBytes <- BS.readFile manifestPath
  let receiptDirectory = work </> ".exact-compilations"
  receiptsBefore <- doesDirectoryExist receiptDirectory >>= \exists ->
    if exists then listDirectory receiptDirectory else pure []
  prematureCertificate <- doesFileExist (segmentDirectory </> "certified-products.cbor")
  when prematureCertificate (fail "staged segment published its original certificate before completion")
  receiptsAfterItems <- doesDirectoryExist receiptDirectory >>= \exists ->
    if exists then listDirectory receiptDirectory else pure []
  unless (receiptsAfterItems == receiptsBefore) $
    fail "staged segment published a compilation receipt before completion"
  stagedFiles <- listDirectory segmentDirectory
  let requiredOutputs = ["module-product-manifest.cbor","module-product-pack.cbor","module-package-imports.cbor","dependencies.json"]
      materializedOutputs = filter (\name ->
        any (`isSuffixOf` name)
          [".finalized.core",".finalized.hi",".finalized.packages.cbor",".finalized.certificate.cbor"]
        || name == "execution-source.cbor") stagedFiles
      corruptionTargets = requiredOutputs ++ materializedOutputs
  unless ("module-products.cbor" `notElem` stagedFiles && all (`elem` stagedFiles) requiredOutputs
      && any (".finalized.core" `isSuffixOf`) materializedOutputs
      && any (".finalized.hi" `isSuffixOf`) materializedOutputs
      && any (".finalized.packages.cbor" `isSuffixOf`) materializedOutputs) $
    fail ("producer fixture omitted a required staged output role: " ++ show stagedFiles)
  forM_ corruptionTargets $ \name -> do
    let path = segmentDirectory </> name
    owned <- BS.readFile path
    let refuse label = do
          before <- doesDirectoryExist receiptDirectory >>= \exists ->
            if exists then listDirectory receiptDirectory else pure []
          published <- try (publishStagedOriginalProducts paired sharedCertificate)
            :: IO (Either IOException CertifiedOriginalProducts)
          after <- doesDirectoryExist receiptDirectory >>= \exists ->
            if exists then listDirectory receiptDirectory else pure []
          certificateExists <- doesFileExist (segmentDirectory </> "certified-products.cbor")
          when (label == "changed" && name == "module-product-pack.cbor") $
            unless (case published of
                Left failure -> "fresh exact output changed before publication" `isInfixOf` show failure
                Right _ -> False) $
              fail "changed row pack did not reach the staged output seal check"
          unless (case published of Left _ -> after == before && not certificateExists; _ -> False) $
            fail ("staged " ++ label ++ " output published authority: " ++ name)
    removeFile path
    refuse "missing"
    BS.writeFile path owned
    BS.writeFile path (BS.singleton 0)
    refuse "changed"
    BS.writeFile path owned
  _ <- publishStagedOriginalProducts paired sharedCertificate
  sharedFacts <- readCertificateCodecFacts work (segmentDirectory </> "certified-products.cbor")
  let witnessIdentity = \case
        CodecSourceOwner _ _ _ _ binder -> binder
        CodecRetainedOwner binder _ -> binder
        CodecPackageOwner _ _ _ binder -> binder
      witnessTable = Map.fromList (zip [0..] (map witnessIdentity (codecCertificateOwners sharedFacts)))
      issuedInputs = Map.fromList
        [ ((unit,name,ordinal),traverse (`Map.lookup` witnessTable) references)
        | (unit,name,groups) <- codecCertificateModuleReferences sharedFacts, (ordinal,references) <- groups ]
  unless (issuedInputs == Map.map Just projectedInputs) $
    fail "published segment witnesses changed the projected input identities or occurrence order"
  receiptsAfterCompletion <- doesDirectoryExist receiptDirectory >>= \exists ->
    if exists then listDirectory receiptDirectory else pure []
  let expectedReceiptCount = length receiptsBefore + case preparedExactCompilation paired of
        Nothing -> 0
        Just _ -> 1
  unless (length receiptsAfterCompletion == expectedReceiptCount) $
    fail "completed staged segment did not publish exactly one compilation receipt"
  unless (codecCertificateModules sharedFacts == codecCertificateModules ordinaryFacts
      && null (codecCertificateTargets sharedFacts)) $
    fail "completed staged segment changed original certification facts"
  fragments <- readFragmentBodies segmentDirectory
  case fragments of
    first:second:rest -> do
      let offer body = (SHA.hash body,fromIntegral (BS.length body))
          (otherDigest,otherLength) = offer second
          offers = sort [offer first,(otherDigest,otherLength + 1)]
          offeredDirectory = captureDirectory </> "partial-row-offer"
      offeredStage <- writeCertifiedSegmentProducts offers mempty [work] currentInterfaces offeredDirectory paired issuedContext
      _ <- publishStagedOriginalProducts paired offeredStage
      offeredManifest <- BS.readFile (offeredDirectory </> "module-product-manifest.cbor")
      offeredPack <- readCodecTerm (offeredDirectory </> "module-product-pack.cbor")
      unless (offeredManifest == manifestBytes
          && offeredPack == TList [TString "TPFRAGPACK",TInt 1,TList (map TBytes (second:rest))]) $
        fail "row transport changed the semantic manifest or withheld a row without its exact offered length and digest"
    _ -> fail "partial-offer control needs two distinct issued module products"
  let packetDirectory = captureDirectory </> "projected-packet"
  packetCertificate <- writeCertifiedProductsKeepingWithOriginals [work] currentInterfaces
    packetDirectory paired (Just issuedContext) [("usesGood",currentProgram)]
  let packetFinalized = certifiedFinalizedArtifacts packetCertificate
  withFileObservations $ \observations ->
    forM_ (Map.elems (finalizedLocalAdmissions packetFinalized)) $ \local -> do
      let (interface,_,_) = localFinalizedInterface local
      unless (takeDirectory (exactPath interface) == packetDirectory)
        (fail "reused original packet retained another packet's payload custody")
      revalidateLocalFinalizedAdmissionWith observations local >>= either fail pure
  unless (map moduleProductInput (certifiedOriginalProducts packetCertificate)
      == map moduleProductInput (certifiedOriginalProducts currentCertificate)) $
    fail "packet payload custody changed the issued original group inventory"
  let originAdmissions = Map.elems (finalizedLocalAdmissions (certifiedFinalizedArtifacts currentCertificate))
  originInterface <- case originAdmissions of
    local : _ -> pure (let (interface,_,_) = localFinalizedInterface local in interface)
    [] -> fail "reused packet control has no actual finalized source owner"
  originBytes <- BS.readFile (exactPath originInterface)
  when (BS.null originBytes) (fail "captured original interface is empty")
  let refusedDirectory = captureDirectory </> "changed-origin-packet"
  BS.writeFile (exactPath originInterface) (BS.cons (BS.head originBytes `xor` 1) (BS.tail originBytes))
  changedOrigin <- try (writeCertifiedProductsKeepingWithOriginals [work] currentInterfaces
      refusedDirectory paired (Just issuedContext) [("usesGood",currentProgram)])
    `finally` BS.writeFile (exactPath originInterface) originBytes
    :: IO (Either SomeException CertifiedOriginalProducts)
  case changedOrigin of
    Left failure -> fail ("captured finalized original depended on its old origin path: " ++ show failure)
    Right reused -> unless (map moduleProductInput (certifiedOriginalProducts reused)
        == map moduleProductInput (certifiedOriginalProducts currentCertificate)) $
      fail "changed old origin path altered the captured original packet"
  restoredCertificate <- writeCertifiedProductsKeepingWithOriginals [work] currentInterfaces
    packetDirectory paired (Just issuedContext) [("usesGood",currentProgram)]
  unless (map moduleProductInput (certifiedOriginalProducts restoredCertificate)
      == map moduleProductInput (certifiedOriginalProducts currentCertificate)) $
    fail "restored capture did not independently reproduce the original packet"
  pendingBodyCache <- newPreparedBodyCache
  pendingRawCache <- newOriginalProjectionCollector
  (withCompilerExecutor (const (pure ())) serialCompilerExecutionGrant >=> finishCompletion) $ \executor -> do
    let inputs = PreparedModuleCompletionInputs Nothing
          (Set.fromList (map pmModule (pprModules paired)))
          (Map.unions (map pmSitedSiblings (pprModules paired))) (pprNativeInputBasis paired) (ReuseContext 0 "fixture") (prCanonicalInterfaceAdmissions (pprPipelineResult paired)) Map.empty Nothing
          (prShippedSources (pprPipelineResult paired))
        completionOrder = [consumer,ownerModule,provider,independent]
    (observer,pendingWorklist) <- observeOriginalProjectionWithRecovery pendingRawCache
      pendingBodyCache executor Map.empty [] Nothing pairedEnv pairedInterfaces
      (pmModule consumer) Nothing inputs
    -- The consumer completes before both owners it references. Their queued
    -- native tasks provide definitions; no original recovery capability exists.
    forM_ completionOrder $ \value -> do
      observePreparedModule observer value
      completedPreparedModule observer value
    pendingProducts <- prepareOriginalProductsWithWorklist pendingWorklist pairedEnv
      Nothing pairedInterfaces currentContext Set.empty (pprModules paired)
    unless (preparedModuleProductOutcomes (preparedProductInventory pendingProducts)
        == preparedModuleProductOutcomes (preparedProductInventory rawContext)) $
      fail "queued source owners became missing originals during native completion order"
  -- Repeated native/display demand consumes the same completed canonical
  -- bodies, not just a projection of the original frontend result.
  capturedFixture <- capturePreparedFixture work paired
  nativeScopePath <- writeGenuineCandidateNativeScope
    ["ProjectionOwner","ProjectionUnavailableProvider","ProjectionIndependent"]
    ["ProjectionOwner","ProjectionUnavailableProvider","ProjectionIndependent"] work capturedFixture
  nativeScope <- readExactScope nativeScopePath >>= either fail pure
  originalNativeAvailabilityChecks pairedEnv nativeScope
    [(unitString (moduleUnit owner),moduleNameString (moduleName owner),groups)
      | (owner,Right groups) <- preparedModuleProductOutcomes completeProducts]
  capturedScopePath <- writeGenuineCandidateLexicalScope []
    ["ProjectionOwner","ProjectionUnavailableProvider","ProjectionIndependent"] work capturedFixture
  capturedScope <- scopedReadExactScope compiler capturedScopePath >>= either fail pure
  let sourceFreeScope = emptySessionScope {ssRoot=work,ssExactScope=Just capturedScopePath}
      compileConsumer = scopedCompileCompleted compiler ProcessDirectory
        (PreparedProducts Nothing) Set.empty (ExactScopeCompile GeneralCompile capturedScope)
        (Just sourceFreeScope) (work </> "ProjectionConsumer.hs") [work] Nothing
  -- Install the interfaces once. The pending completions borrow the same
  -- originals but recover disjoint bodies or none before publishing.
  compileConsumer >>= publishCompilerOnlyRecovery
  delayed <- compileConsumer
  current <- compileConsumer
  emptyBranch <- compileConsumer
  let captured = completedCompilerResult current
      recovery = completedCompilerRecovery current
      bodyCache = compilerPreparedBodies recovery
      rawCache = compilerOriginalProjections recovery
  unless (preparedNames captured == ["ProjectionConsumer"]) $
    fail "original cache fixture unexpectedly supplied recovered source bodies"
  capturedContext <- prepareCompilerProjectionContext captured Map.empty (pmModule consumer)
    "usesGood" [] Nothing
  let capturedEnv = prHscEnv (pprPipelineResult captured)
      demandFrom executor branch context =
        let prepared = completedCompilerResult branch
            caches = completedCompilerRecovery branch
        in prepareOriginalProductsWithCache (pprNativeInputBasis prepared) (compilerPreparedBodies caches)
          (Just (compilerOriginalProjections caches)) executor (prHscEnv (pprPipelineResult prepared))
          (Just capturedScope) (pprProductInterfaces prepared) context Set.empty (pprModules prepared)
      demand executor = demandFrom executor current capturedContext
      recoveredIdentities products = fmap Map.fromList $ forM
        [value | value <- indexedHomeModules (preparedProductIndex products), pmModule value /= pmModule consumer] $ \value -> do
          stable <- makeStableName value
          pure (pmModule value,stable)
  (withCompilerExecutor (const (pure ())) serialCompilerExecutionGrant >=> finishCompletion) $ \executor -> do
    firstDemand <- demand executor
    secondDemand <- demand executor
    firstBodies <- recoveredIdentities firstDemand
    secondBodies <- recoveredIdentities secondDemand
    unless (Map.keysSet firstBodies == Set.fromList [pmModule ownerModule,pmModule provider]
        && firstBodies == secondBodies) $
      fail "repeat original demand rebuilt a completed canonical owner or lost its transitive group"
    capturedConsumer <- case pprModules captured of
      [value] -> pure value
      _ -> fail "raw cache control requires its actual source target"
    let unrelated = SymbolIdentity "main" "UnrelatedNewCell" "value" "fresh" Nothing
        projectRaw chosen = projectCachedOriginalHomeModuleProducts (pprNativeInputBasis captured) rawCache capturedEnv
          (pprProductInterfaces captured) chosen capturedConsumer
    (unrelatedHit,_) <- projectRaw (capturedContext
      {projectionRetainedGenerations=Map.singleton unrelated 1})
    (relevantHit,_) <- projectRaw (capturedContext
      {projectionRetainedGenerations=Map.singleton known 1})
    unless (unrelatedHit && not relevantHit) $
      fail "raw original cache missed unrelated inventory growth or reused a changed demanded generation"
    let inputs = PreparedModuleCompletionInputs Nothing
          (Set.fromList (map pmModule (pprModules captured)))
          (Map.unions (map pmSitedSiblings (pprModules captured))) (pprNativeInputBasis captured) (ReuseContext 0 "fixture") (scopeCanonicalInterfaces capturedScope) Map.empty Nothing
          (prShippedSources (pprPipelineResult captured))
    (observer,earlyWorklist) <- observeOriginalProjectionWithRecovery rawCache bodyCache executor
      Map.empty [] Nothing capturedEnv (pprProductInterfaces captured) (pmModule consumer)
      (Just capturedScope) inputs
    forM_ (pprModules captured) (observePreparedModule observer)
    forM_ (pprModules captured) (completedPreparedModule observer)
    earlyDemand <- prepareOriginalProductsWithWorklist earlyWorklist capturedEnv
      (Just capturedScope) (pprProductInterfaces captured) capturedContext Set.empty (pprModules captured)
    earlyBodies <- recoveredIdentities earlyDemand
    unless (earlyBodies == firstBodies) $
      fail "completion-driven original demand rebuilt or changed its completed native owners"
    -- A generation used only by a recovered owner must invalidate adoption,
    -- even when the target's own raw inputs still match the earlier worklist.
    changedProducts <- prepareOriginalProductsWithWorklist earlyWorklist capturedEnv
      (Just capturedScope) (pprProductInterfaces captured)
      (capturedContext {projectionRetainedGenerations=Map.singleton bad 1})
      Set.empty (pprModules captured)
    let changedOwner = lookup (pmModule ownerModule)
          (preparedModuleProductOutcomes (preparedProductInventory changedProducts))
    case changedOwner of
      Just (Right groups) | bad `notElem` concatMap projectedBinders groups -> pure ()
      other -> fail ("recovered-only generation change adopted stale original groups: " ++ show other)
    -- Cached recovery and terminal validation consume the admitted body; its
    -- old producer path is no longer terminal authority.
    ownerProof <- maybe (fail "cache fixture lacks its canonical owner") pure
      (Map.lookup ("main","ProjectionOwner") (scopeModuleInterfaceProofs capturedScope))
    core <- maybe (fail "cache fixture lacks original Core") pure (canonicalCoreArtifact ownerProof)
    originalCore <- BS.readFile (canonicalCorePath core)
    (do
      BS.appendFile (canonicalCorePath core) "changed"
      snapshotDemand <- demand executor
      snapshotBodies <- recoveredIdentities snapshotDemand
      unless (snapshotBodies == firstBodies)
        (fail "cached original recovery replaced captured Core after producer mutation")
      terminal <- revalidateExactScope capturedEnv capturedScope
      unless (either (const False) (const True) terminal)
        (fail "terminal original validation depended on its captured Core path")
      ) `finally` BS.writeFile (canonicalCorePath core) originalCore
    let independentBody branch = do
          let prepared = completedCompilerResult branch
          acquire <- newPreparedOriginalModuleTaskPreparer (prHscEnv (pprPipelineResult prepared))
            (compilerPreparedBodies (completedCompilerRecovery branch)) capturedScope
          acquire (pprFrozenSiblings prepared) (pmModule independent) >>= \case
            Nothing -> fail "independent original missing from the admitted scope"
            Just (_,observation,task) -> do
              body <- runPreparedModuleTask task >>= makeStableName
              pure (observation,body)
        checkPublished expected failure = do
          next <- compileConsumer
          context <- prepareCompilerProjectionContext (completedCompilerResult next) Map.empty
            (pmModule consumer) "usesGood" [] Nothing
          bodies <- demandFrom executor next context
          actual <- recoveredIdentities bodies
          unless (actual == firstBodies) (fail failure)
          (observation,body) <- independentBody next
          case expected of
            Nothing -> unless (observation == PreparedBodyMiss) $
              fail "an unpublished independent original escaped its completion"
            Just original -> unless (observation == PreparedBodyReused && body == original) $
              fail "publication lost the independent original"
    (initial,delayedBody) <- independentBody delayed
    unless (initial == PreparedBodyMiss) (fail "independent original was already warm")
    publishCompilerOnlyRecovery current
    checkPublished Nothing "ordinary publication lost the recovered originals"
    publishCompilerOnlyRecovery delayed
    checkPublished (Just delayedBody) "delayed publication displaced recovered originals"
    publishCompilerOnlyRecovery emptyBranch
    checkPublished (Just delayedBody) "empty publication displaced recovered originals"
  let wrongUnitBinders = Set.map (\identity -> identity {symbolUnit = "other-unit"}) providerBinders
  case requireOriginalExecutableGlobals pairedEnv (Set.union wrongUnitBinders incompleteBinders)
      (programGlobals badProgram) of
    Left (UnavailableOriginalHomeDependencies missing)
      | Set.fromList missing == demanded -> pure ()
    other -> fail ("different-unit original granted native ownership: " ++ show other)
  let retainedGlobals =
        [if globalIdentity global `Set.member` demanded
          then global {globalRequiredGeneration = Just 7} else global
        | global <- programGlobals badProgram]
  unless (requireOriginalExecutableGlobals pairedEnv incompleteBinders retainedGlobals
      == Right ()) $
    fail "retained generation reopened its original native implementation"
  _ <- certifyProjectedProducts work "independent-after-product-rejection" paired incompleteProducts
    [("safe", safeProgram)] pairedEnv >>= either fail pure
  copyFile "test-source-boot/fixtures/MetadataQuoteSupport.hs" (work </> "MetadataQuoteSupport.hs")
  original <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty CertifyHomeProductsCompile
    Nothing (work </> "MetadataQuoteSupport.hs") [work] Nothing
  prepared <- case [value | value <- pprModules original
      , moduleNameString (moduleName (pmModule value)) == "MetadataQuoteSupport"] of
    [value] -> pure value
    _ -> fail "projection fixture lacks its actual GHC source product"
  binder <- case [binder | (binding, _) <- pmBindings prepared, binder <- topBinders binding] of
    value : _ -> pure value
    [] -> fail "projection fixture lacks an original binder"
  let context = ProjectionContext "test" "matched"
        (TargetDescriptor X86_64 LittleEndian 64 64 "sysv64" []) Map.empty Map.empty
        (SymbolIdentity "main" "MetadataQuoteSupport" "value" "answerValue" Nothing)
        [] Nothing Nothing Nothing Nothing
      rejected = prepared { preparedSiteRejections = [SiteRejection binder "projection fixture refusal"] }
      originals = [prepared, rejected]
      products = projectPreparedModuleProducts context originals
      expected = [(pmModule value, projectPreparedModuleGroups context value) | value <- originals]
      encode outcomes = [encodeModuleProducts [(T.pack (unitString (moduleUnit owner)),
            T.pack (moduleNameString (moduleName owner)), BS.empty, groups)]
          | (owner, Right groups) <- outcomes]
      actual = preparedModuleProductOutcomes products
  unless (actual == expected && encode actual == encode expected
      && encode (preparedModuleProductOutcomes products) == encode expected
      && any (\case (_, Left (RejectedTypedSite "projection fixture refusal")) -> True; _ -> False) actual) $
    fail "shared original projection changed module bytes, ordinals or typed refusal"
  putStrLn "original projection products: actual source bytes/ordinals and retained typed refusal passed"

candidateRequestSitedSiblings :: IO ()
candidateRequestSitedSiblings = withScratch candidateRequestSitedSiblingsAt

candidateRequestSitedSiblingsAt :: FilePath -> IO ()
candidateRequestSitedSiblingsAt work = do
  let requestDir = work </> "Tidepool" </> "Actors" </> "Internal"
      replyDir = work </> "Tidepool" </> "Agent" </> "Reply"
      owner = requestDir </> "Agent.hs"
      target = work </> "HydratedRequestTarget.hs"
      candidates = ["Tidepool.Internal.RequestSite", "Tidepool.Agent.Reply.Internal"]
      owners = candidates ++ ["Tidepool.Actors.Internal.Agent"]
  createDirectoryIfMissing True requestDir
  createDirectoryIfMissing True replyDir
  createDirectoryIfMissing True (work </> "Tidepool/Internal")
  copyFile "lib/Tidepool/Internal/RequestSite.hs" (work </> "Tidepool/Internal/RequestSite.hs")
  copyFile "test-source-boot/fixtures/HydratedRequestOwnerWithAlternative.hs" owner
  copyFile "test-source-boot/fixtures/HydratedReplyOwner.hs" (replyDir </> "Internal.hs")
  copyFile "test-source-boot/fixtures/HydratedRequestTarget.hs" target
  original <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty CertifyHomeProductsCompile
    Nothing target [work] Nothing
  originals <- newOriginalInterfaceArtifacts (prHscEnv (pprPipelineResult original))
    (pprFinalizedModules original) [] work
  originalFixture <- capturePreparedFixture work original
  capturedPath <- writeGenuineCandidateLexicalScope candidates owners work originalFixture
  scopePath <- writeGenuineEmptyMetadataScope work
  let scope = emptySessionScope { ssRoot = work, ssExactScope = Just scopePath }
  -- Native candidates retain their original certified interfaces. The request owner is
  -- compiled from source here and retained only in the canonical lexical scope.
  reused <- runPipelineSessionSelected (PreparedProducts (Just (manifest work)))
    Set.empty GeneralCompile (Just scope) target [work] Nothing
  unless (Set.fromList (map candidateModule (pprAcceptedCandidates reused)) == Set.fromList candidates
      && any ((== "Tidepool.Actors.Internal.Agent") . dependencyModuleName)
        (dependencyModules (preparedFreshDependencies reused))) $
    fail "typed sibling regression did not admit the requested originals"
  unless (Set.fromList (preparedNames reused) == Set.fromList ["Tidepool.Actors.Internal.Agent","HydratedRequestTarget"]
      && Set.fromList (map moduleNameString (Map.keys (pprFinalizedModules reused)))
        == Set.fromList ["Tidepool.Actors.Internal.Agent","HydratedRequestTarget"]) $
    fail "typed sibling regression did not compile its deliberately fresh request owner and target"
  forM_ (pprAcceptedCandidates reused) $ \candidate -> do
    bytes <- BS.readFile (candidateInterface candidate)
    captured <- originalInterfaceBytes originals
      (mkModule (stringToUnit (candidateUnit candidate)) (mkModuleName (candidateModule candidate)))
      >>= maybe (fail "typed sibling candidate lacks its captured original interface") pure
    unless (candidateUnit candidate == "main"
        && bytes == captured && candidateInterfaceSha256 candidate == digest captured) $
      fail "typed sibling candidate changed its exact original interface custody"
  case filter ((== "HydratedRequestTarget") . moduleNameString . moduleName . pmModule) (pprModules reused) of
    [prepared] | null (pmSiteRejections prepared), [site] <- pmYieldSites prepared
      , isJust (ysRequestTypeSignatures site) -> pure ()
    _ -> fail "hydrated request surface lost its exact typed sibling or site identity"
  -- Both deliveries select from the same cold, fully certified original.
  -- The mixed candidate/source result above has inherited custody and cannot
  -- be recertified as an ordinary fresh compiler result.
  fullScopePath <- writeGenuineCandidateLexicalScope []
    (owners ++ ["HydratedRequestTarget"]) work originalFixture
  fullScope <- readExactScope fullScopePath >>= either fail pure
  fullBodies <- newPreparedBodyCache
  let fullOwner = mkModule (stringToUnit "main") (mkModuleName "HydratedRequestTarget")
      fullEnv = prHscEnv (pprPipelineResult original)
      siblingsA = Map.unions (map pmSitedSiblings (pprModules original))
      acquireFull cache siblings = do
        prepare <- newPreparedOriginalModuleTaskPreparer fullEnv cache fullScope
        prepare siblings fullOwner >>= \case
          Nothing -> fail "authenticated full original site owner became unavailable"
          Just (_,observation,task) -> do
            prepared <- runPreparedModuleTask task
            unless (length (pmYieldSites prepared) == 1 && null (pmSiteRejections prepared)
                && all (isJust . ysRequestTypeSignatures) (pmYieldSites prepared)) $
              fail "full original cache control lost its genuine typed request suspension site"
            stable <- makeStableName prepared
            pure (observation == PreparedBodyReused,stable,prepared)
  alternative <- case [binder | prepared <- pprModules original
      , moduleNameString (moduleName (pmModule prepared)) == "Tidepool.Actors.Internal.Agent"
      , (binding,_) <- pmBindings prepared, binder <- topBinders binding
      , getOccString binder == "requestAlternativeSited"] of
    [binder] -> pure binder
    _ -> fail "full original cache control lacks its compiled alternate typed helper"
  let siblingsB = Map.insert "Tidepool.Actors.Internal.Agent.request" alternative siblingsA
  (coldHit,coldIdentity,cold) <- acquireFull fullBodies siblingsA
  (warmHit,warmIdentity,_) <- acquireFull fullBodies siblingsA
  -- One committed A version can lend its body only to the receiver that
  -- observes the same helper. B must acquire and elaborate its own site.
  donor <- freezePreparedBodyCache fullBodies
  fresh <- freshExactContext fullEnv
  let exactRows = scopeInterfaces fullScope
  captured <- readScopedInterfaceClosure fresh fullScope [iface | (iface,_,_) <- exactRows] []
    >>= either fail pure
  installed <- hydrateInterfaceInputs fresh captured
  proofs <- forM exactRows $ \(iface,path,seal) -> do
    proof <- maybe (fail "site control lost its canonical certificate") pure
      (Map.lookup (exactUnit iface,exactModule iface) (scopeModuleInterfaceProofs fullScope))
    packageBytes <- scopeOriginalBytes fullScope path seal
    packages <- either fail pure (decodeCapturedPackageImports iface packageBytes)
    pure (proof,packages)
  Just canonical <- captureCanonicalOriginalInputs (scopeProducerSha256 fullScope)
    [CanonicalOriginalBatch installed proofs]
  -- Both receivers finish independent admission before either task runs.
  -- A task may join only while the producer is actually lowering. The timer
  -- guards against deadlock, thread state establishes the order.
  active <- newActiveOriginals
  let launch task use = do
        done <- newEmptyMVar
        bracket (forkFinally task (putMVar done))
          (\thread -> killThread thread >> void (readMVar done)) $ \thread -> use thread (readMVar done)
      waiting thread = threadStatus thread >>= \case
        ThreadBlocked BlockedOnMVar -> pure ()
        ThreadFinished -> fail "canonical task finished without joining its active peer"
        ThreadDied -> fail "canonical task died while joining its active peer"
        _ -> yield >> waiting thread
      prepareOne policy available = do
        bodies <- newPreparedBodyCache
        prepare <- newPreparedCanonicalModuleTaskPreparer (hydratedExactEnvironment installed)
          bodies canonical (\_ _ -> pure (shareOriginalLowering active policy))
        prepare available fullOwner >>= \case
          Just (_,PreparedBodyMiss,task) -> pure (task,prepare available fullOwner)
          _ -> fail "cold canonical task unexpectedly inherited a published body"
      domain = BS.replicate 32 7
      supportFor prepare available = prepare available fullOwner >>= \case
        Nothing -> fail "missing original support owner"
        Just (admitted,support) -> do
          let result = SymbolIdentity "main" "HydratedRequestTarget" "value" "result" Nothing
          HomeWork _ _ get <- maybe (fail "missing request component") pure (homeWorkFor support result)
          (observation,task) <- get
          pure (Just (admitted,observation,task))
      prepareComponent policy available = do
        bodies <- newPreparedBodyCache
        let sharing = SharedHomes domain (shareOriginalLowering active policy)
              (const (pure ())) (const (pure []))
        prepare <- newPreparedCanonicalHome (hydratedExactEnvironment installed) bodies
          sharing (lookupCanonicalOriginalInput canonical)
        supportFor prepare available >>= \case
          Just (_,PreparedBodyMiss,task) -> pure (task,supportFor prepare available)
          _ -> fail "cold unit unexpectedly inherited a published original"
      checkSharing prepare samePolicy sameHelper cancelProducer = do
        (firstTask,_) <- prepare True siblingsA
        (nextTask,repeatTask) <- prepare samePolicy (if sameHelper then siblingsA else siblingsB)
        entered <- newEmptyMVar
        release <- newEmptyMVar
        notes <- newIORef []
        let observed name = isPrefixOf ("tidepool-count name=world.cell." ++ name ++ " ")
            block entry = when (observed "canonical_lowerings" entry)
              (putMVar entered () >> takeMVar release)
            receive entry = modifyIORef' notes (entry:)
        withTiming $ launch (withCompilerDiagnostics block (runPreparedModuleTask firstTask)) $ \producer result -> do
          takeMVar entered
          launch (withCompilerDiagnostics receive (runPreparedModuleTask nextTask)) $ \peer answer -> do
            if samePolicy then waiting peer else void (answer >>= either throwIO pure)
            if cancelProducer then killThread producer else putMVar release ()
            result >>= \case
              Left err | cancelProducer && fromException err == Just ThreadKilled -> pure ()
              Left err -> throwIO err
              Right _ -> when cancelProducer (fail "cancelled canonical producer completed")
            accepted <- answer >>= either throwIO pure
            events <- readIORef notes
            let count name = length (filter (observed name) events)
                actual = (count "canonical_lowerings",count "concurrent_canonical_bodies",count "concurrent_canonical_mismatches")
                expected | not samePolicy || cancelProducer = (1,0,0)
                         | sameHelper = (0,1,0)
                         | otherwise = (1,0,1)
            unless (actual == expected && preparedSiteDependenciesEquivalent cold accepted == sameHelper
                && length (pmYieldSites accepted) == 1 && null (pmSiteRejections accepted))
              (fail ("canonical task ignored its policy, typed helper or cancellation: " ++ show (actual,expected)))
            repeatTask >>= \case
              Just (_,PreparedBodyReused,warm) -> do
                issued <- evaluate accepted >>= makeStableName
                repeated <- runPreparedModuleTask warm >>= evaluate >>= makeStableName
                unless (issued == repeated) (fail "receiver lost its private warm allocation")
              _ -> fail "receiver did not publish its completed canonical task"
  forM_ [prepareOne,prepareComponent] $ \prepare ->
    forM_ [(True,True,False),(True,False,False),(False,True,False),(True,True,True)] $
      \(policy,helper,cancel) -> timeout 30000000 (checkSharing prepare policy helper cancel)
        >>= maybe (fail ("concurrent canonical task timeout " ++ show (policy,helper,cancel))) pure
  -- A complete donor is insufficient for component coordinates. Once the
  -- component has been prepared, transfer only across the issuing domain and
  -- a matching typed site. Each receiving scope retains its own resolver.
  unitBodies <- newPreparedBodyCache
  let share issuer offers = SharedHomes issuer IndependentOriginal (const (pure ())) (const (pure offers))
      acquireUnit cache sharing available = do
        prepare <- newPreparedExactHome fullEnv cache sharing fullScope
        Just (_,reuse,task) <- supportFor prepare available
        body <- runPreparedModuleTask task
        unless (length (pmYieldSites body) == 1 && null (pmSiteRejections body)) $
          fail "request component lost its typed site"
        pure (reuse,body)
  (initial,unit) <- acquireUnit unitBodies (share domain [HomeOffer donor
    (\_ -> fail "a complete module donated a partial ordinal")]) siblingsA
  unless (initial == PreparedBodyMiss) (fail "complete and component body caches overlapped")
  unitDonor <- freezePreparedBodyCache unitBodies
  forM_ [(domain,siblingsA,PreparedBodyReused),(domain,siblingsB,PreparedBodyMiss),
      (BS.replicate 32 6,siblingsA,PreparedBodyMiss)] $ \(issuer,available,expected) -> do
    isolated <- newPreparedBodyCache
    transfers <- newIORef (0 :: Int)
    let offer = HomeOffer unitDonor (\_ -> modifyIORef' transfers (+1))
    (reuse,accepted) <- acquireUnit isolated (share issuer [offer]) available
    count <- readIORef transfers
    unless (reuse == expected && count == fromEnum (expected == PreparedBodyReused)) $
      fail ("wrong cross-context unit transfer " ++ show (expected,reuse,count))
    when (reuse == PreparedBodyReused) $ do
      a <- evaluate unit >>= makeStableName
      b <- evaluate accepted >>= makeStableName
      unless (a /= b && preparedSiteDependenciesEquivalent unit accepted) $
        fail "component receiver did not rebind its site and resolver"
  [_,incompatible] <- forM [(siblingsA,True),(siblingsB,False)] $ \(supplied,expectedReuse) -> do
    targetBodies <- newPreparedBodyCache
    transfer <- newPreparedCanonicalModuleTaskPreparer (hydratedExactEnvironment installed) targetBodies canonical $ \receiver version -> do
      let borrow = inheritOriginalVersion receiver targetBodies version [pure (donor,())]
      inherited <- borrow
      repeated <- borrow
      case (expectedReuse,inherited,repeated) of
        (True,OriginalInherited _ (),OriginalAlreadyPresent) -> pure ()
        (False,OriginalUnavailable,OriginalUnavailable) -> pure ()
        _ -> fail "canonical sibling ignored the typed helper or replaced an admitted projection key"
      pure IndependentOriginal
    transfer supplied fullOwner >>= \case
      Just (_,observation,task) -> do
        output <- runPreparedModuleTask task
        current <- evaluate output >>= makeStableName
        unless ((observation == PreparedBodyReused) == expectedReuse && current /= coldIdentity
            && preparedSiteDependenciesEquivalent cold output == expectedReuse
            && length (pmYieldSites output) == 1 && null (pmSiteRejections output))
          (fail "canonical sibling did not rebind or reprepare the selected typed body")
      Nothing -> fail "canonical sibling lost the admitted typed owner"
    freezePreparedBodyCache targetBodies
  -- The newest donor has the exact version but a different typed helper.
  -- The older compatible body must issue its own projection evidence.
  targetBodies <- newPreparedBodyCache
  transfer <- newPreparedCanonicalModuleTaskPreparer (hydratedExactEnvironment installed) targetBodies canonical $ \receiver version -> do
    examined <- newIORef []
    let offer tag body = modifyIORef' examined (tag:) >> pure (body,tag)
        unexpected = fail "canonical sibling continued past a selected allocation"
        borrow = inheritOriginalVersion receiver targetBodies version
    inherited <- borrow [offer False incompatible,offer True donor,unexpected]
    repeated <- borrow [offer True donor,unexpected]
    order <- readIORef examined
    case (inherited,repeated,reverse order) of
      (OriginalInherited _ True,OriginalAlreadyPresent,[False,True,True]) -> pure ()
      _ -> fail "canonical sibling missed an older compatible site or mixed up its evidence"
    pure IndependentOriginal
  transfer siblingsA fullOwner >>= \case
    Just (_,PreparedBodyReused,task) -> do
      output <- runPreparedModuleTask task
      unless (preparedSiteDependenciesEquivalent cold output)
        (fail "canonical sibling selected the incompatible typed body")
    _ -> fail "canonical sibling failed to reuse the older exact version"
  (changedHit,changedIdentity,changed) <- acquireFull fullBodies siblingsB
  (changedAgainHit,changedAgainIdentity,_) <- acquireFull fullBodies siblingsB
  (restoredHit,restoredIdentity,_) <- acquireFull fullBodies siblingsA
  unless (not coldHit && warmHit && coldIdentity == warmIdentity
      && not changedHit && changedAgainHit && changedIdentity == changedAgainIdentity
      && coldIdentity /= changedIdentity && restoredHit && coldIdentity == restoredIdentity
      && not (preparedSiteDependenciesEquivalent cold changed)) $
    fail "canonical original site cache rebuilt a retained A/B/A view or reused a changed helper"
  reofferedScope <- readExactScope fullScopePath >>= either fail pure
  prepareReoffered <- newPreparedOriginalModuleTaskPreparer fullEnv fullBodies reofferedScope
  prepareReoffered siblingsA fullOwner >>= \case
    Just (admission,PreparedBodyReused,task) -> do
      reusedBody <- runPreparedModuleTask task >>= evaluate >>= makeStableName
      let key = ("main","HydratedRequestTarget")
      currentProof <- maybe (fail "reoffered original lacks its current canonical proof") pure
        (Map.lookup key (scopeModuleInterfaceProofs reofferedScope))
      oldProof <- maybe (fail "original scope lost its canonical proof") pure
        (Map.lookup key (scopeModuleInterfaceProofs fullScope))
      returnedIdentity <- evaluate (admittedOriginalProof admission) >>= makeStableName
      currentIdentity <- evaluate currentProof >>= makeStableName
      oldIdentity <- evaluate oldProof >>= makeStableName
      let currentRows = [row | row@(artifact,_,_) <- scopeInterfaces reofferedScope
            , (exactUnit artifact,exactModule artifact) == key]
      unless (reusedBody == coldIdentity && returnedIdentity == currentIdentity
          && returnedIdentity /= oldIdentity && currentRows == [admittedOriginalInterface admission])
        (fail "cached original body retained an old request admission instead of issuing current custody")
    _ -> fail "new admitted scope rebuilt an unchanged cached original body"
  bracket (lookupEnv "TIDEPOOL_DISABLE_BODY_REUSE")
    (maybe (unsetEnv "TIDEPOOL_DISABLE_BODY_REUSE") (setEnv "TIDEPOOL_DISABLE_BODY_REUSE")) $ \_ -> do
      setEnv "TIDEPOOL_DISABLE_BODY_REUSE" "1"
      prepare <- newPreparedOriginalModuleTaskPreparer fullEnv fullBodies fullScope
      prepare siblingsA fullOwner >>= \case
        Just (_,PreparedBodyDisabled,task) -> do
          forced <- runPreparedModuleTask task
          forcedIdentity <- evaluate forced >>= makeStableName
          unless (forcedIdentity /= coldIdentity
              && preparedSiteDependenciesEquivalent forced cold) $
            fail "body-disable control skipped real lowering or changed admitted site facts"
        _ -> fail "body-disable control did not identify its normally eligible original"
      freshBodies <- newPreparedBodyCache
      prepareCold <- newPreparedOriginalModuleTaskPreparer fullEnv freshBodies fullScope
      prepareCold siblingsA fullOwner >>= \case
        Just (_,PreparedBodyMiss,task) -> do
          _ <- runPreparedModuleTask task
          pure ()
        _ -> fail "body-disable control mislabeled a cold miss as disabled"
  (reenabledHit,reenabledIdentity,_) <- acquireFull fullBodies siblingsA
  unless (reenabledHit && reenabledIdentity == coldIdentity) $
    fail "body-disable calibration displaced the normal completed original"
  fullRaw <- newOriginalProjectionCollector
  fullContext <- prepareCompilerProjectionContext original Map.empty fullOwner "result" [] Nothing
  let rawFor prepared = projectCachedOriginalHomeModuleProducts (pprNativeInputBasis original) fullRaw fullEnv
        (pprProductInterfaces original) fullContext prepared
  (coldRawHit,_) <- rawFor cold
  (changedRawHit,_) <- rawFor changed
  (restoredRawHit,_) <- rawFor cold
  unless (not coldRawHit && not changedRawHit && restoredRawHit) $
    fail "canonical original A/B/A views lost their completed raw projection handles"
  -- Concurrent lanes decode the same canonical owner independently and
  -- finish disjoint components. A retains its plan, so the first B request
  -- must rebind. A second commit must retain that allocation and its rows.
  ownersSnapshot <- newOwnerInterfaceCache >>= freezeOwnerInterfaceCache
  let mergeBodies = mergePreparedBodySnapshots ownersSnapshot ownersSnapshot
      requests = "Tidepool.Actors.Internal.Agent"
      requestOwner = mkModule (stringToUnit "main") (mkModuleName requests)
      requestSymbol occurrence = SymbolIdentity "main" (T.pack requests) "value" occurrence Nothing
      symbolB = requestSymbol "keepResponseResultAuthority"
      acquire cache symbol expected = do
        prepare <- newPreparedExactHome fullEnv cache (share domain []) fullScope
        Just (admitted,support) <- prepare siblingsA requestOwner
        HomeWork _ _ get <- maybe (fail "missing merge control component") pure (homeWorkFor support symbol)
        (reuse,task) <- get
        unless (reuse == expected) (fail ("unexpected component cache result " ++ show (reuse,expected)))
        prepared <- runPreparedModuleTask task >>= evaluate
        pure (admittedOriginalModule admitted,prepared)
      projectB cache prepared = do
        selection <- beginSupportSelection (pprNativeInputBasis original) cache fullEnv
          (pprProductInterfaces original) fullContext prepared >>= maybe (fail "missing support roster") pure
        let (selected,_) = extendSupportSelection (Set.singleton symbolB) selection
        (hit,indexed) <- finishSupportSelection selected
        unless (symbolB `Set.member` rawOriginalProductBinders (indexedOriginalRaw indexed))
          (fail "merged support omitted the requested binder")
        pure hit
  bodiesA <- newPreparedBodyCache
  bodiesB <- newPreparedBodyCache
  (planA,componentA) <- acquire bodiesA (requestSymbol "requestAlternativeSited") PreparedBodyMiss
  (planB,componentB) <- acquire bodiesB symbolB PreparedBodyMiss
  unless (pmHomeUnit componentA /= pmHomeUnit componentB && not (sameFinalizedInterfaceOwner planA planB)
      && finalizedInterfaceNameCache planA == finalizedInterfaceNameCache planB)
    (fail "merge control needs disjoint units from independent decodes in one NameCache")
  combined <- mergeBodies <$> freezePreparedBodyCache bodiesA <*> freezePreparedBodyCache bodiesB
  receiving <- thawPreparedBodyCache combined
  (issuer,transferred) <- acquire receiving symbolB PreparedBodyReused
  originalB <- makeStableName componentB
  firstB <- makeStableName transferred
  unless (sameFinalizedInterfaceOwner issuer planA && firstB /= originalB)
    (fail "B did not rebind to A's retained plan")
  rawBefore <- newOriginalProjectionCollector >>= freezeOriginalProjectionCache
  rawReceiving <- thawOriginalProjectionCache rawBefore
  firstHit <- projectB rawReceiving transferred
  incoming <- freezePreparedBodyCache receiving
  projected <- freezeOriginalProjectionCache rawReceiving
  let retained = mergeBodies combined incoming
      rawRetained = issuedProjectionSnapshot requestOwner [] retained
        (mergeOriginalProjectionSnapshots rawBefore projected)
  discarded <- thawOriginalProjectionCache (issuedProjectionSnapshot requestOwner [] combined projected)
  discardedHit <- projectB discarded transferred
  when discardedHit (fail "an unretained allocation kept a usable projection")
  next <- thawPreparedBodyCache retained
  (nextIssuer,repeated) <- acquire next symbolB PreparedBodyReused
  secondB <- makeStableName repeated
  secondHit <- thawOriginalProjectionCache rawRetained >>= \cache -> projectB cache repeated
  unless (sameFinalizedInterfaceOwner nextIssuer planA && not firstHit)
    (fail "support projection control lost A's plan or skipped its cold projection")
  unless (firstB == secondB && secondHit)
    (fail ("merged HOME component B lost its transfer: same allocation = " ++ show (firstB == secondB)
      ++ ", projection hit = " ++ show secondHit))
  completedBodies <- freezePreparedBodyCache fullBodies
  selectedBodies <- thawPreparedBodyCache (restrictPreparedBodySnapshot (Set.singleton fullOwner) completedBodies)
  (selectedHit,selectedIdentity,_) <- acquireFull selectedBodies siblingsA
  unless (selectedHit && selectedIdentity == coldIdentity) $
    fail "completed original owner selection discarded its older matching site view"
  retainedScope <- readExactScope capturedPath >>= either fail pure
  unless (Set.fromList (map (snd . fst) (scopeLexical retainedScope)) == Set.fromList owners
      && null (scopeProducts retainedScope) && null (scopeExecutionOwners retainedScope)) $
    fail "typed sibling metadata closure lost source authority or acquired native execution"
  removeFile owner
  removeFile (work </> "Tidepool/Internal/RequestSite.hs")
  removeFile (replyDir </> "Internal.hs")
  captured <- runPipelineSessionSelected (PreparedProducts Nothing)
    Set.empty GeneralCompile (Just (scope {ssExactScope=Just capturedPath})) target [work] Nothing
  unless (null (pprAcceptedCandidates captured)
      && preparedNames captured == ["HydratedRequestTarget"]
      && all ((`notElem` owners) . dependencyModuleName) (dependencyModules (preparedFreshDependencies captured))) $
    fail "typed sibling regression did not exclude captured originals from downsweep"
  case pprModules captured of
    [prepared] | null (pmSiteRejections prepared), [site] <- pmYieldSites prepared
      , isJust (ysRequestTypeSignatures site) -> pure ()
    _ -> fail "source-free exact request surface lost its typed sibling or site identity"
  unless (map pmYieldSites (pprModules captured) == map pmYieldSites
      (filter ((== "HydratedRequestTarget") . moduleNameString . moduleName . pmModule) (pprModules reused))) $
    fail "source-free sibling hydration changed the original typed suspension site"
  putStrLn "candidate typed siblings: native candidates plus fresh request owner and source-free canonical owners retain requestSited and typed sites"

-- The production inventory preserves every identity field and global
-- requirement; malformed controls mutate only the issued packet.
candidateCompactInventory :: IO ()
candidateCompactInventory = withScratch $ \work -> do
  ownedInputTransportCodecChecks
  let identity = SymbolIdentity "main" "Fixture" "value" "entry" Nothing
      identities = [identity,identity {symbolRecordParent=Just "Parent"}
        ,identity {symbolUnit="other"},identity {symbolModule="Other"}
        ,identity {symbolNamespace="data"},identity {symbolOccurrence="other"}]
      plain = CandidateGlobal identity LiftedRefRep Nothing False Nothing
      globals = [plain,plain {candidateGlobalRep=IntRep 64}
        ,plain {candidateGlobalSignature=Just (Signature [LiftedRefRep] (Returns [IntRep 64]))}
        ,plain {candidateGlobalSignature=Just (Signature [AddressRep] (Returns [IntRep 64]))}
        ,plain {candidateGlobalSignature=Just (Signature [LiftedRefRep] (Returns [WordRep 64]))}
        ,plain {candidateGlobalSignature=Just (Signature [LiftedRefRep] NoSuccess)}
        ,plain {candidateGlobalSignature=Just (Signature [LiftedRefRep] CallerResult)}
        ,plain {candidateGlobalEvaluated=True},plain {candidateGlobalGeneration=Just 0}
        ,plain {candidateGlobalGeneration=Just 7}]
      groups = [CandidateGroup 91 identities globals,CandidateGroup 3 [identity] (reverse globals)]
  emptyPath <- writeCandidateCodecFixture work EmptyCandidateInventory
  emptyCandidates <- readModuleCandidates emptyPath >>= either fail pure
  unless (case emptyCandidates of [candidate] -> null (candidateGroups candidate); _ -> False) $
    fail "production empty inventory codec added a structural group"
  issuedPath <- writeCandidateCodecFixture work CompactCandidateInventory
  issued <- readCodecTerm issuedPath
  (symbols,globalTable,rows,fields) <- case issued of
    TList values@[TString "TPMCAN",TString "12",symbols,globalTable,TList rows,_,_,_] ->
      pure (symbols,globalTable,rows,values)
    _ -> fail "production compact fixture has another candidate envelope"
  let envelope symbolTable globals' rows' = TList (replace 2 symbolTable
        (replace 3 globals' (replace 4 (TList rows') fields)))
      readFixture name value = do
        let path = work </> (name ++ ".cbor")
            bytes = toStrictByteString (encodeTerm value)
        unless (BS.length bytes <= 4 * 1024 * 1024) (fail "decoder fixture exceeds wire bound")
        BS.writeFile path bytes
        readModuleCandidates path
      refuse name expected value = readFixture name value >>= \case
        Left reason | expected `isInfixOf` reason -> pure ()
                    | otherwise -> fail (name ++ " failed at the wrong bound: " ++ reason)
        Right _ -> fail ("candidate compact decoder accepted " ++ name)
  case (symbols,globalTable) of
    (TList symbolRows,TList globalRows) | length symbolRows == length identities
      && length globalRows == length globals -> pure ()
    _ -> fail "production inventory merged complete identities or global requirements"
  decoded <- readModuleCandidates issuedPath >>= either fail pure
  capturedOffer <- captureCandidateManifest issuedPath >>= either fail pure
  issuedBytes <- BS.readFile issuedPath
  BS.writeFile issuedPath (BSC.pack "changed after capture")
  capturedDecoded <- readCapturedModuleCandidatesWithGraphs [] capturedOffer >>= either fail pure
  unless (capturedDecoded == decoded) $
    fail "candidate admission did not consume its captured envelope"
  readModuleCandidates issuedPath >>= \case
    Left _ -> pure ()
    Right _ -> fail "candidate envelope drift was accepted by a new capture"
  BS.writeFile issuedPath issuedBytes
  unless (map candidateGroups decoded == [groups,reverse groups]) $
    fail "compact inventory changed exact values, order or ordinal"
  firstRow <- case rows of
    TList row:_ | length row == 17 -> pure row
    _ -> fail "production candidate fixture has another row layout"
  let badGroup binders globalRefs = [TList (replace 10
        (TList [TList [TInt 91,TList binders,TList globalRefs]]) firstRow)]
  refuse "unavailable-symbol" "unavailable" (envelope symbols globalTable (badGroup [TInt 65535] []))
  refuse "unavailable-global" "unavailable" (envelope symbols globalTable (badGroup [] [TInt 65535]))
  forM_ [("out-of-range",TInt 65536),("negative",TInt (-1))
      ,("u64-max",TInteger (2 ^ (64 :: Int) - 1)),("beyond-u64",TInteger (2 ^ (64 :: Int)))] $ \(label,index) ->
    forM_ [("symbol",badGroup [index] []),("global",badGroup [] [index])] $ \(kind,invalidRows) ->
      readFixture (kind ++ "-" ++ label) (envelope symbols globalTable invalidRows) >>= \case
        Left _ -> pure ()
        Right _ -> fail ("candidate compact decoder accepted " ++ kind ++ " " ++ label ++ " index")
  let danglingGlobals = TList [TList [TInt 65535,TList [TString "lifted",TInt 0],TNull,TBool False,TNull]]
  refuse "dangling-global-symbol" "unavailable" (envelope symbols danglingGlobals rows)
  refuse "duplicate-owner" "duplicate module candidate"
    (envelope symbols globalTable (take 1 rows ++ take 1 rows))
  refuse "oversized-symbol-table" "table exceeds" (envelope (TList (replicate 65537 TNull)) globalTable rows)
  refuse "oversized-global-table" "table exceeds" (envelope symbols (TList (replicate 65537 TNull)) rows)
  forM_ [("oversized-binder-list",badGroup (replicate 65537 (TInt 65535)) [])
      ,("oversized-global-list",badGroup [] (replicate 65537 (TInt 65535)))] $ \(label,invalidRows) ->
    refuse label "candidate inventory exceeds bound" (envelope symbols globalTable invalidRows)
  refuse "oversized-group-list" "too many original groups" (envelope symbols globalTable
    [TList (replace 10 (TList (replicate 65537 TNull)) firstRow)])
  let lifted = TList [TString "lifted",TInt 0]
      oversizedSignature arguments results = TList [TList
        [TInt 0,lifted,TList [TList arguments,TList [TString "returns",TList results]],TBool False,TNull]]
  refuse "oversized-signature-arguments" "candidate inventory exceeds bound"
    (envelope symbols (oversizedSignature (replicate 257 lifted) []) rows)
  refuse "oversized-signature-results" "candidate inventory exceeds bound"
    (envelope symbols (oversizedSignature [] (replicate 257 lifted)) rows)
  let oversizedPath = work </> "oversized-wire.cbor"
  BS.writeFile oversizedPath (BS.replicate (4 * 1024 * 1024 + 1) 0)
  readModuleCandidates oversizedPath >>= \case
    Left reason | "candidate manifest exceeds four MiB" `isInfixOf` reason -> pure ()
    result -> fail ("candidate compact decoder did not enforce captured wire bound: " ++ show result)
  expandedPath <- writeCandidateCodecFixture work BoundedExpandedCandidateInventory
  expanded <- readCodecTerm expandedPath
  expandedAggregate <- case expanded of
    TList values@[_,_,_,_,TList [TList row],_,_,_] -> pure (TList
      (replace 4 (TList [TList row,TList (replace 1 (TString "Other") row)]) values))
    _ -> fail "production expanded-bound fixture has another candidate envelope"
  shared <- readFixture "shared-aggregate" expandedAggregate >>= either fail pure
  let sharedBinders = concatMap (concatMap candidateGroupBinders . candidateGroups) shared
      sharedGlobals = concatMap (concatMap candidateGroupGlobals . candidateGroups) shared
      longIdentity = identity {symbolOccurrence=T.replicate 2048 "x"}
      longSignature = Signature (replicate 256 LiftedRefRep) (Returns (replicate 256 (IntRep 64)))
      longGlobal = CandidateGlobal longIdentity LiftedRefRep (Just longSignature) False Nothing
      expectedGroup = CandidateGroup 0 (replicate 1536 longIdentity) (replicate 1536 longGlobal)
      -- Occurrence text alone exceeds the old expanded budget. This lower
      -- bound does not reproduce the retired decoder's size calculation.
      repeatedTextBytes = sum (map (BS.length . TE.encodeUtf8 . symbolOccurrence) sharedBinders)
  unless (map candidateModule shared == ["Fixture","Other"]
      && map candidateGroups shared == [[expectedGroup],[expectedGroup]]
      && repeatedTextBytes > 4 * 1024 * 1024) $
    fail "compact fixture did not preserve its oversized hypothetical expansion and exact values"
  sharedValues "symbol identities" sharedBinders
  sharedValues "globals" sharedGlobals
  sharedValues "signatures" (mapMaybe candidateGlobalSignature sharedGlobals)
  -- Historical decoder refusals retain only their unsupported framing.
  refuse "unsupported6" "unsupported" (TList [TString "TPMCAN",TString "6",TList rows])
  refuse "unsupported7" "unsupported" (TList [TString "TPMCAN",TString "7",TList rows,fields !! 5])
  refuse "unsupported11" "unsupported" (TList (replace 1 (TString "11") fields))
  putStrLn "candidate compact inventory: production codec values/order/ordinals, complete interning, unavailable/out-of-range indices, dangling globals, duplicate owners, shared identities/globals/signatures beyond legacy expansion, table/list/signature/wire bounds and unsupported6/7/11 passed"
  where
    replace index value fields = [if ordinal == index then value else field
      | (ordinal,field) <- zip [0::Int ..] fields]
    sharedValues label values = case values of
      first:rest | not (null rest) -> do
        original <- evaluate first >>= makeStableName
        forM_ rest $ \value -> do
          repeated <- evaluate value >>= makeStableName
          unless (original == repeated) (fail ("compact inventory copied shared " ++ label))
      _ -> fail ("compact fixture lacks repeated " ++ label)

-- This exercises framing only: decoding a descriptor does not open its FD or
-- issue a canonical proof. Artifact admission separately authenticates bytes.
ownedInputTransportCodecChecks :: IO ()
ownedInputTransportCodecChecks = do
  let text = TString . T.pack
      seal = replicate 64 '0'
      owner = [text seal,text "main",text "WireFixture"]
      imageKey bytes = digest (toStrictByteString (encodeTerm (TList
        ([text "TPORIGINALINPUT1"] ++ owner ++
          [TList [TList [text "iface",text seal,TInt bytes]]]))))
      part bytes index offset = TList [text "iface",text "/logical/iface.hi",text seal
        ,TInt bytes,TList [text "/original/iface.hi"],TList [TInt index,TInteger offset]]
      image bytes index offset = TList (owner ++ [text (imageKey bytes),TList [part bytes index offset]])
      arena extent = TList [text "/proc/1/fd/3",TInteger extent]
      envelope arenas images = TList [text "continue-originals",TList arenas,TList images]
      valid = envelope [arena 4096] [image 16 0 8]
      decode value = deserialiseFromBytes decodeInputAcquisition
        (BSL.fromStrict (toStrictByteString (encodeTerm value)))
      accepted value = case decode value of Right (remaining,_) -> BSL.null remaining; Left _ -> False
      refuse label value = when (accepted value) (fail ("owned transport parser accepted " ++ label))
  unless (accepted valid) (fail "owned transport parser refused a bounded indexed range")
  forM_ [("absent arena",envelope [] [image 16 0 8])
        ,("absent index",envelope [arena 4096] [image 16 1 8])
        ,("negative offset",envelope [arena 4096] [image 16 0 (-1)])
        ,("overflowing offset",envelope [arena 4096] [image 16 0 (2^(64::Int)-1)])
        ,("range outside extent",envelope [arena 16] [image 16 0 1])
        ,("zero part",envelope [arena 16] [image 0 0 0])
        ,("duplicate endpoint",envelope [arena 4096,arena 4096] [image 16 0 8])
        ,("excessive extent",envelope [arena (2^(63::Int))] [image 16 0 8])
        ,("duplicate owner",envelope [arena 4096] [image 16 0 8,image 16 0 8])
        ,("legacy acquisition",TList [text "continue-originals",TList [image 16 0 8]])] $
    uncurry refuse
  forM_ ["/tmp/arena","/proc/self/fd/3","/proc/01/fd/3","/proc/1/fd/03","/proc/0/fd/3"] $ \endpoint ->
    refuse "noncanonical endpoint" (envelope [TList [text endpoint,TInt 4096]] [image 16 0 8])
  case valid of
    TList [tag,arenas,TList [TList fields]] -> do
      forM_ [0,1,2,3] $ \index -> refuse "changed image identity"
        (TList [tag,arenas,TList [TList [if position==index then text "changed" else field
          | (position,field) <- zip [0::Int ..] fields]]])
    _ -> fail "owned transport test envelope changed shape"
  result <- quickCheckWithResult stdArgs {maxSuccess=128} $
    forAll ((,,) <$> choose (0,4096) <*> choose (0,8192) <*> choose (0,4096)) $
      \(extent,offset,bytes) ->
        let expected = bytes > 0 && offset + bytes <= extent
            value = envelope [arena extent] [image (fromInteger bytes) 0 offset]
        in classify expected "bounded range" $ classify (not expected) "range refusal" $
          counterexample (show (extent,offset,bytes)) (accepted value == expected)
  unless (isSuccess result) (fail "owned transport framing disagreed with independent range arithmetic")
  putStrLn "owned input transport: 128 range cases, index/extent/overflow/zero/endpoint/owner/identity/legacy refusals passed"

-- The expected ordered owners come from the genuine pre-adapter census. B is
-- admitted as an exact compiler Original while only A is reused as a candidate.
candidateSourceExactOriginal :: IO ()
candidateSourceExactOriginal = withTiming $ withScratch $ \work -> do
  let parent = "CandidateOriginalParent"
      child = "OptionalAnchor"
      target = work </> "CandidateOriginalTarget.hs"
  forM_ [parent,child,"CandidateOriginalTarget"] $ \name ->
    copyFile ("test-source-boot/fixtures" </> name ++ ".hs") (work </> name ++ ".hs")
  cold <- runPipelineSelected (PreparedProducts Nothing) target [work]
  fixture <- capturePreparedFixture work cold
  writeGenuineCandidateManifestFor [parent,child] work fixture
  scopePath <- writeGenuineExecutionScope [child] [child] work fixture
  exact <- readExactScope scopePath >>= either fail pure
  childProduct <- case [product | product <- scopeAvailableOriginalProducts exact
      , originalModule product == child] of
    [product] -> pure product
    _ -> fail "candidate child control lost its issued compiler Original"
  offered <- readModuleCandidates (manifest work) >>= either fail pure
  candidate <- case filter ((== parent) . candidateModule) offered of
    [value] -> pure value
    _ -> fail "candidate child control lost its genuine parent offer"
  let descriptor = candidateNativeCensus candidate
  census <- readOriginalNativeCensus (candidateNativeCensusPath descriptor) (candidateNativeCensusSha256 descriptor)
  let groups = Native.nativeCensusGroupObservations census
      sourceRows = [row | row@((_,name,_,_,_),_,_) <- Native.nativeCensusSourceRequirements census, name == child]
      childIdentity = (originalUnit childProduct,originalModule childProduct,originalVersion childProduct,
        originalIfaceSha256 childProduct,originalProductSha256 childProduct)
      packageRows = [global | group <- groups,global <- Native.nativeGroupGlobals group
        , Native.NativePackageImport{} <- [Native.nativeGlobalImport global]]
      observedOwner global = case Native.nativeGlobalImport global of
        Native.NativeSourceImport (unit,name,version,_,_) ordinal binder ->
          Right (CodecSourceOwner unit name (Just version) (fromIntegral ordinal) binder)
        Native.NativePackageImport unit name seal binder -> Right (CodecPackageOwner unit name seal binder)
        Native.NativeRetainedImport binder generation -> Right (CodecRetainedOwner binder generation)
        Native.NativeOriginalBindingImport{} -> Left "context-free candidate acquired a direct Original binding"
  unless (not (null sourceRows) && not (null packageRows)
      && all (\(targetOwner,ordinal,binder) -> targetOwner == childIdentity
          && any (\group -> originalOrdinal group == ordinal && binder `elem` originalBinders group)
            (originalGroups childProduct)) sourceRows) $
    fail "candidate source control lacks nonempty exact child and captured package premises"
  expected <- either fail pure $ forM groups $ \group ->
    (fromIntegral (Native.nativeGroupOrdinal group),) <$> traverse observedOwner (Native.nativeGroupGlobals group)
  let session = emptySessionScope {ssRoot=work,ssExactScope=Just scopePath}
      compile selected = runPipelineSessionSelected (PreparedProducts (Just selected)) Set.empty GeneralCompile
        (Just session) target [work] Nothing
      certify label prepared = do
        unless (map candidateModule (pprAcceptedCandidates prepared) == [parent]
            && child `notElem` preparedNames prepared) $
          fail "candidate source control did not separate candidate parent from exact child"
        let env = prHscEnv (pprPipelineResult prepared)
            output = work </> label
        createDirectory output
        context <- prepareCompilerProjectionContext prepared Map.empty
          (tcg_mod (prTargetTcGblEnv (pprPipelineResult prepared))) "result" [] Nothing
        originals <- newOriginalInterfaceArtifacts env (pprFinalizedModules prepared)
          (retainedOriginalInterfaces prepared) output
        products <- prepareOriginalProducts (pprNativeInputBasis prepared) env
          (compilationScope <$> preparedExactCompilation prepared) (pprProductInterfaces prepared)
          context (Set.fromList (Map.elems (pprOriginalBindings prepared))) (pprModules prepared)
        admitted <- admitCurrentOriginalProducts originals output prepared products
        staged <- writeCertifiedSegmentProducts [] mempty [work] originals output prepared admitted
        validateStagedNativeInputs staged (pprNativeInputBasis prepared)
        _ <- publishStagedOriginalProducts prepared staged
        facts <- readCertificateCodecFacts work (output </> "certified-products.cbor")
        actual <- case [rows | (unit,name,rows) <- codecCertificateModuleReferences facts
            , unit == "main",name == parent] of
          [rows] -> forM rows $ \(ordinal,indices) -> do
            owners <- forM indices $ \index ->
              if index >= 0 && index < length (codecCertificateOwners facts)
                then pure (codecCertificateOwners facts !! index)
                else fail "candidate certificate has an unavailable observed witness"
            pure (ordinal,owners)
          _ -> fail "candidate certificate omitted or duplicated its parent"
        unless (actual == expected) $
          fail "candidate certification changed its historical ordered source/package witnesses"
  prepared <- compile (manifest work)
  admission <- case pprCandidateAdmissions prepared of
    [value] -> pure value
    _ -> fail "candidate child control lacks its unique admitted parent"
  let lexicalPackages = [(packageUnit root,packageModule root)
        | root <- packageInterfaces (preparedCandidateRoots admission)]
      definingPackages = [(unit,name) | global <- packageRows
        , symbolOccurrence (Native.nativeGlobalIdentity global) == "reverse"
        , Native.NativePackageImport unit name _ _ <- [Native.nativeGlobalImport global]]
  unless (any ((== "Data.List") . snd) lexicalPackages && not (null definingPackages)
      && all (`notElem` lexicalPackages) definingPackages) $
    fail "candidate package control lost its real facade/defining-owner distinction"
  certify "accepted" prepared
  nativeTerm <- readCodecTerm (candidateNativeCensusPath descriptor)
  (header,leaves) <- case nativeTerm of
    TList [TString "TPHOMEOWNERS",TInt 9,TBytes bytes,fragments] ->
      case deserialiseFromBytes decodeTerm (BSL.fromStrict bytes) of
        Right (remaining,TList fields@(_:TString "complete":_))
          | BSL.null remaining, length fields == 8 -> pure (fields,fragments)
        _ -> fail "candidate lacks a complete native header"
    _ -> fail "candidate lacks the fragment envelope"
  manifestTerm <- readCodecTerm (manifest work)
  let putField index value fields = take index fields ++ [value] ++ drop (index + 1) fields
      alteredManifest label field value = case manifestTerm of
        TList fields | length fields == 8 -> do
          rows <- case fields !! 4 of
            TList values -> pure values
            _ -> fail "genuine candidate envelope lost its rows"
          let changed = [case row of
                TList values@(TString _:TString name:_) | T.unpack name == parent ->
                  TList (putField field value values)
                _ -> row | row <- rows]
              path = work </> (label ++ ".manifest.cbor")
          BS.writeFile path (toStrictByteString (encodeTerm (TList (putField 4 (TList changed) fields))))
          pure path
        _ -> fail "genuine candidate envelope changed its shape"
      copiedCensus label changed = do
        unless (changed /= nativeTerm) (fail (label ++ " did not change the real native census"))
        let path = work </> (label ++ ".native.cbor")
            bytes = toStrictByteString (encodeTerm changed)
        BS.writeFile path bytes
        alteredManifest label 16 (TList [TString "native-census",TString (T.pack path),TString (T.pack (digest bytes))])
      -- Change the issued coverage or the edge roster while preserving
      -- every fragment, including its ordered global slots and body digest.
      changeHeader f = TList [TString "TPHOMEOWNERS",TInt 9,
        TBytes (toStrictByteString (encodeTerm (TList (f header)))),leaves]
      edit index f fields = putField index (f (fields !! index)) fields
      changeRows f (TList rows) = TList (map f rows)
      changeRows _ _ = error "genuine admitted census lost a row table"
      editGlobalOwners f = edit 7 (changeRows (\case
        TList [ordinal,owners] -> TList [ordinal,changeRows f owners]
        _ -> error "genuine native edge roster changed its shape"))
      changeGlobalOwners = changeHeader . editGlobalOwners
      flipSeal (TString sha) = case T.uncons sha of
        Just (first,rest) -> TString (T.cons (if first == '0' then '1' else '0') rest)
        Nothing -> error "genuine native seal is empty"
      flipSeal _ = error "genuine native seal is not text"
      childSeal index = changeHeader $ edit 2 (changeRows (\row -> case row of
        TList values@[TString _,TString name,_,_,_] | T.unpack name == child ->
          TList (putField index (flipSeal (values !! index)) values)
        _ -> row))
      sourceOwner f owner = case owner of
        TList values@[TString "source",_,TString name,_,_,_] | T.unpack name == child -> TList (f values)
        _ -> owner
      absentOrdinal = 1 + maximum (map originalOrdinal (originalGroups childProduct))
      wrongOrdinal = changeGlobalOwners (sourceOwner (putField 4 (TInteger (fromIntegral absentOrdinal))))
      wrongBinder = changeGlobalOwners (sourceOwner (\values -> case values !! 5 of
        TList identity -> putField 5 (TList (putField 3 (TString "unissuedChildBinder") identity)) values
        _ -> error "genuine source binder changed its shape"))
      requireNativeRefusal label changed expectedFailure = do
        offeredPath <- copiedCensus label changed
        received <- compile offeredPath
        unless (map candidateModule (pprAcceptedCandidates received) == [parent]) $
          fail (label ++ " did not reach the admitted native inventory boundary")
        refused <- try (certify label received) :: IO (Either NativeInventoryError ())
        unless (case refused of Left reason -> expectedFailure reason; _ -> False) $
          fail (label ++ " did not receive its native inventory refusal: " ++ show refused)
  forM_ [("child-interface-seal",3),("child-native-seal",4)] $ \(label,index) ->
    requireNativeRefusal label (childSeal index) (\case NativeInventoryGroupConflict{} -> True; _ -> False)
  requireNativeRefusal "child-ordinal" wrongOrdinal (\case NativeInventoryMissingGroup{} -> True; _ -> False)
  let offeredCandidate label altered = do
        offeredPath <- copiedCensus label altered
        readModuleCandidates offeredPath >>= either fail pure >>= \rows -> case
            filter ((== parent) . candidateModule) rows of
          [value] -> pure value
          _ -> fail (label ++ " lost its offered candidate")
  partial <- offeredCandidate "selected-all" (changeHeader (putField 1 (TString "selected")))
  validateCandidateNativeCensus (preparedCandidateProof admission) partial >>= \case
    Left CandidateNativeCensusPartial -> pure ()
    other -> fail ("selected fragments became a complete native candidate: " ++ show other)
  changedCandidate <- offeredCandidate "child-binder" wrongBinder
  validateCandidateNativeCensus (preparedCandidateProof admission) changedCandidate >>= \case
    Left (CandidateNativeCensusUnreadable reason)
      | "native source global disagrees with its owner" `isInfixOf` reason -> pure ()
    other -> fail ("inconsistent child binder escaped its actual census ingress: " ++ show other)
  let packageSeals = edit 3 (changeRows (\case
        TList [unit,name,seal] -> TList [unit,name,flipSeal seal]
        _ -> error "genuine package owner changed its shape"))
      packageEdges = editGlobalOwners (\case
        TList [TString "package",unit,name,seal,binder] ->
          TList [TString "package",unit,name,flipSeal seal,binder]
        owner -> owner)
      changedPackages = changeHeader (packageSeals . packageEdges)
  packagePath <- copiedCensus "defining-package-seal" changedPackages
  packagePrepared <- compile packagePath
  requireUserError "changed recorded defining package seal"
    "native product certification failed: candidate package witness differs from its recorded owner"
    (certify "defining-package-seal" packagePrepared)
  sidecarBytes <- BS.readFile (candidatePackageImports candidate)
  let sidecarCopy = work </> "changed-sidecar.cbor"
  BS.writeFile sidecarCopy (BS.snoc sidecarBytes 0)
  sidecarPath <- alteredManifest "lexical-sidecar" 11 (TString (T.pack sidecarCopy))
  (sidecarPrepared,diagnostics) <- captureDiagnostics (compile sidecarPath)
  unless (parent `notElem` map candidateModule (pprAcceptedCandidates sidecarPrepared)
      && any (\line -> "owner=\"main:CandidateOriginalParent\"" `isInfixOf` line
        && "reason=CandidatePackageRead" `isInfixOf` line) (lines diagnostics)) $
    fail "changed actual lexical sidecar escaped candidate package admission"
  putStrLn "candidate source exact Original: nonempty child/full seals, ordered witnesses, prior overlap, 2child-seals/ordinal/binder and separate defining-package/lexical-sidecar refusals passed"

candidateGhcLoad :: IO ()
candidateGhcLoad = withTiming $ withScratch $ \work -> do
  forM_ ["MetadataQuoteSupport.hs", "MetadataQuoter.hs", "MetadataQuotedTarget.hs"] $ \name ->
    copyFile ("test-source-boot/fixtures" </> name) (work </> name)
  let helper = mkModuleName "MetadataQuoteSupport"
      restore = copyFile "test-source-boot/fixtures/MetadataQuoteSupport.hs" (work </> "MetadataQuoteSupport.hs")
      changed = copyFile "test-source-boot/fixtures/MetadataQuoteSupportChanged.hs" (work </> "MetadataQuoteSupport.hs")
  scopePath <- writeGenuineEmptyMetadataScope work
  let scope = emptySessionScope { ssRoot = work, ssExactScope = Just scopePath }
  original <- runPipelineSelected (PreparedProducts Nothing) (work </> "MetadataQuoter.hs") [work]
  originalFixture <- capturePreparedFixture work original
  let originalEnv = prHscEnv (pprPipelineResult original)
      sourceDirectory = work </> "source-native-prior"
  createDirectory sourceDirectory
  sourceContext <- prepareCompilerProjectionContext original Map.empty
    (tcg_mod (prTargetTcGblEnv (pprPipelineResult original))) "__result" [] Nothing
  sourceInterfaces <- newOriginalInterfaceArtifacts originalEnv (pprFinalizedModules original)
    (retainedOriginalInterfaces original) sourceDirectory
  sourceProducts <- prepareOriginalProducts (pprNativeInputBasis original) originalEnv
    (compilationScope <$> preparedExactCompilation original) (pprProductInterfaces original)
    sourceContext Set.empty (pprModules original)
  sourceAdmitted <- admitCurrentOriginalProducts sourceInterfaces sourceDirectory original sourceProducts
  sourcePrior <- writeCertifiedSegmentProducts [] mempty [work] sourceInterfaces
    (sourceDirectory </> "staged") original sourceAdmitted
  nativeScopePath <- writeGenuineExecutionScope ["MetadataQuoteSupport"] ["MetadataQuoteSupport"] work originalFixture
  exactPrepared <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty GeneralCompile
    (Just scope {ssExactScope=Just nativeScopePath}) (work </> "MetadataQuotedTarget.hs") [work] Nothing
  let otherDirectory = work </> "crossed-native-census"
  createDirectory otherDirectory
  copyFile "test-source-boot/fixtures/RetainedSummaryProvider.hs" (otherDirectory </> "RetainedSummaryProvider.hs")
  writeFile (otherDirectory </> "CensusOtherConsumer.hs")
    "module CensusOtherConsumer where\nimport RetainedSummaryProvider\nvalue = answer\n"
  otherPrepared <- runPipelineSelected (PreparedProducts Nothing)
    (otherDirectory </> "CensusOtherConsumer.hs") [otherDirectory]
  otherFixture <- capturePreparedFixture otherDirectory otherPrepared
  writeGenuineCandidateManifestFor ["RetainedSummaryProvider"] otherDirectory otherFixture
  genuineCandidates <- readModuleCandidates (manifest otherDirectory) >>= either fail pure
  otherCensus <- case filter ((== "RetainedSummaryProvider") . candidateModule) genuineCandidates of
    [candidate] -> pure (candidateNativeCensus candidate)
    _ -> fail "crossed census control lost its genuinely issued second owner"
  writeGenuineCandidateManifestFor ["MetadataQuoteSupport"] work originalFixture
  bracket (lookupEnv "TIDEPOOL_COMPILER_PRODUCER")
    (maybe (unsetEnv "TIDEPOOL_COMPILER_PRODUCER") (setEnv "TIDEPOOL_COMPILER_PRODUCER")) $ \configured -> do
      producer <- maybe (fail "genuine producer configuration disappeared") pure configured
      let altered = case producer of
            first : remaining -> (if first == 'f' then 'e' else 'f') : remaining
            [] -> error "genuine producer was validated before packet issuance"
      forM_ [(Nothing, "CompilerProducerUnavailable"), (Just altered, "CompilerProducerScopeMismatch")] $
        \(replacement, expected) -> do
          maybe (unsetEnv "TIDEPOOL_COMPILER_PRODUCER") (setEnv "TIDEPOOL_COMPILER_PRODUCER") replacement
          refused <- try (runPipelineSessionSelected CheckedEnvironment Set.empty GeneralCompile
            (Just scope) (work </> "MetadataQuotedTarget.hs") [work] Nothing)
            :: IO (Either SomeException CheckedEnvironmentResult)
          case refused of
            Left failure | expected `isInfixOf` show failure -> pure ()
            _ -> fail ("exact fixture trusted its scope without independent producer: " ++ expected)
  withResidentPipelineSelected [work] $ \compile ->
    forM_ [(42, restore), (43, changed), (42, restore)] $ \(expected, install) -> do
      install
      (reused, diagnostics) <- captureDiagnostics $
        compile (PreparedProducts (Just (manifest work))) Set.empty GeneralCompile (Just scope)
          (work </> "MetadataQuotedTarget.hs") [work] Nothing
      let accepted = map candidateModule (pprAcceptedCandidates reused)
          required = if expected == 42 then 1 :: Int else 0
          fresh = preparedNames reused
          helperFrontends = length (filter (==
            "tidepool-canonical-frontend module=MetadataQuoteSupport") (lines diagnostics))
          result = pprPipelineResult reused
      unless (accepted == (if expected == 42 then ["MetadataQuoteSupport"] else [])
          && fresh == ["MetadataQuotedTarget"]
          && helperFrontends == (if expected == 42 then 0 else 1)
          && counterValues "candidate_executable_required" diagnostics == [fromIntegral required]
          && hasPreparedIntResultLiteral expected reused) $
        fail ("native candidate reuse skipped GHC execution or retained an old quoted helper body: "
          ++ show (expected, accepted, fresh) ++ "\n" ++ diagnostics ++ "\n"
          ++ maybe "<missing target finalized Core>" (showSDocUnsafe . ppr)
            (finalizedCoreBindings (tcg_mod (prTargetTcGblEnv result)) reused))
      when (expected == 42) $ do
        admission <- case pprCandidateAdmissions reused of
          [value] -> pure value
          _ -> fail "native census control lacks its genuine admitted candidate"
        let candidate = preparedCandidateOriginal admission
            proof = preparedCandidateProof admission
        _ <- validateCandidateNativeCensus proof candidate >>= either (fail . show) pure
        crossed <- validateCandidateNativeCensus proof candidate {candidateNativeCensus=otherCensus}
        unless (case crossed of Left CandidateNativeCensusOwnerMismatch -> True; _ -> False) $
          fail "candidate native admission accepted another genuinely issued owner's census"
        let groups = candidateGroups candidate
            reordered = reverse groups
        unless (length groups > 1 && reordered /= groups) $
          fail "ordered census control lacks distinct genuine native groups"
        forM_ [candidate {candidateGroups=reordered},candidate {candidateGroups=drop 1 groups}] $ \changed -> do
          refused <- validateCandidateNativeCensus proof changed
          unless (case refused of Left CandidateNativeCensusGroupsMismatch -> True; _ -> False) $
            fail "candidate native admission accepted reordered or omitted genuine group evidence"
      case lookupHpt (hsc_HPT (prHscEnv result)) helper of
        Just hmi | let linkable = hm_linkable hmi
                 , isJust (homeMod_bytecode linkable) || isJust (homeMod_object linkable) -> do
          let supported = Set.fromList
                [binder | candidate <- pprAcceptedCandidates reused
                  , group <- candidateGroups candidate, binder <- candidateGroupBinders group]
              actual = Map.fromList
                [(idName identifier, identity)
                | identifier <- typeEnvIds (md_types (hm_details hmi))
                , let identity = preparedRootIdentity identifier
                , identity `Set.member` supported]
          unless (pprOriginalBindings reused == actual
              && (expected /= 42 || not (Map.null actual))) $
            fail "accepted native original inventory lost current HPT Names or admitted an unsupported binder"
          context <- prepareCompilerProjectionContext reused Map.empty
            (tcg_mod (prTargetTcGblEnv result)) "__result" [] Nothing
          unless (projectionCurrentOriginals context == actual) $
            fail "accepted native original Names disappeared at the projection boundary"
          when (expected == 42) $ do
            helperPrepared <- case [prepared | prepared <- pprModules original
                , moduleName (pmModule prepared) == helper] of
              [prepared] -> pure prepared
              _ -> fail "genuine candidate fixture lost its original prepared owner"
            originalContext <- prepareCompilerProjectionContext original Map.empty
              (pmModule helperPrepared) "__result" [] Nothing
            let projectWith basis modules = projectOriginalHomeModuleProducts basis
                  (prHscEnv (pprPipelineResult original)) (pprProductInterfaces original)
                  originalContext Set.empty modules
                control = projectWith (pprNativeInputBasis original) [helperPrepared]
                crossed = projectWith (pprNativeInputBasis reused) [helperPrepared]
                emptyPrepared = filterPreparedBindings (const False) helperPrepared
                emptyCrossed = projectWith (pprNativeInputBasis reused) [emptyPrepared]
                emitted = Set.fromList [binder | (_,Right groups) <- preparedModuleProductOutcomes control
                  , group <- groups, binder <- projectedBinders group]
                refusesImported products = case preparedModuleProductOutcomes products of
                  [(owner,Left (NativeInventoryProjectionError (ImportedModuleCannotEmitHome imported)))] ->
                    owner == pmModule helperPrepared && imported == owner
                  _ -> False
            unless (not (Set.null (emitted `Set.intersection` supported))) $
              fail "home projection control did not emit the authenticated candidate's original group"
            unless (refusesImported crossed && refusesImported emptyCrossed) $
              fail "HOME lowering lost imported-owner refusal, including its empty group census"
            emptyCache <- newOriginalProjectionCache
            let cacheEmpty basis = projectCachedOriginalHomeModuleProducts basis emptyCache
                  (prHscEnv (pprPipelineResult original)) (pprProductInterfaces original) originalContext emptyPrepared
                settleEmpty withdrawn raw = fst (settleOriginalHomeModuleProductsWithoutOwners
                  (prHscEnv (pprPipelineResult original)) Set.empty withdrawn [raw])
            (freshHit,_) <- cacheEmpty (pprNativeInputBasis original)
            (crossedHit,crossedRaw) <- cacheEmpty (pprNativeInputBasis reused)
            (warmHit,warmRaw) <- cacheEmpty (pprNativeInputBasis reused)
            unless (not freshHit && not crossedHit && warmHit
                && and [refusesImported (settleEmpty withdrawn raw)
                  | raw <- [crossedRaw,warmRaw], withdrawn <- [Set.empty,Set.singleton (pmModule helperPrepared)]]) $
              fail "empty HOME cache lost imported eligibility or its typed refusal on reuse"
            targetPrepared <- case [prepared | prepared <- pprModules original
                , moduleName (pmModule prepared) == mkModuleName "MetadataQuoter"] of
              [prepared] -> pure prepared
              _ -> fail "genuine candidate fixture lost its target prepared owner"
            let foreignGroups = helperPrepared {preparedBindings = pmBindings targetPrepared}
                foreignProjection = projectWith (pprNativeInputBasis original) [foreignGroups]
                refusesForeign omission = case omittedOriginalReason omission of
                  ProjectionFailed (NativeInventoryProjectionError (ForeignHomeGroupBinder owner _)) ->
                    owner == pmModule helperPrepared
                  _ -> False
            unless (any (any refusesForeign . snd) (preparedModuleProductOmissions foreignProjection)) $
              fail "HOME group boundary accepted genuine bindings from a different prepared owner"
            case ([(binder,rhs,facts) | (StgTopLifted (StgNonRec binder rhs),facts) <- pmBindings helperPrepared],
                  [(binder,rhs,facts) | (StgTopLifted (StgNonRec binder rhs),facts) <- pmBindings targetPrepared]) of
              ((local,rhs,free):_,(foreignBinder,foreignRhs,foreignFree):_) -> do
                let mixed = helperPrepared {preparedBindings =
                      [(StgTopLifted (StgRec [(local,rhs),(foreignBinder,foreignRhs)]),unionVarSet free foreignFree)]}
                    mixedProjection = projectWith (pprNativeInputBasis original) [mixed]
                unless (any (any refusesForeign . snd) (preparedModuleProductOmissions mixedProjection)
                    && all (either (const True) null . snd) (preparedModuleProductOutcomes mixedProjection)) $
                  fail "mixed-owner recursive group was partially emitted instead of atomically refused"
              _ -> fail "crossed-owner fixture lacks genuine nonrecursive groups"
            case [(binder,rhs,facts) | (StgTopLifted (StgNonRec binder rhs),facts) <- pmBindings helperPrepared
                , preparedRootIdentity binder `Set.member` emitted] of
              (retained,retainedRhs,retainedFree):(fresh,freshRhs,freshFree):_ -> do
                let mixedLocal = helperPrepared {preparedBindings =
                      (StgTopLifted (StgRec [(retained,retainedRhs),(fresh,freshRhs)]),unionVarSet retainedFree freshFree)
                      : [(binding,free) | (binding,free) <- pmBindings helperPrepared
                          , all (\binder -> binder /= retained && binder /= fresh) (topBinders binding)]}
                    localContext = originalContext {projectionRetainedGenerations =
                      Map.singleton (preparedRootIdentity retained) 7}
                    kept = projectOriginalHomeModuleProducts (pprNativeInputBasis original)
                      (prHscEnv (pprPipelineResult original)) (pprProductInterfaces original)
                      localContext Set.empty [mixedLocal]
                    pair = Set.fromList [preparedRootIdentity retained,preparedRootIdentity fresh]
                unless (any (any (\group -> pair `Set.isSubsetOf` Set.fromList (projectedBinders group)))
                    [groups | (_,Right groups) <- preparedModuleProductOutcomes kept]) $
                  fail "HOME ownership check split a genuine local retained/new recursive group"
              _ -> fail "retained-generation control lacks two genuinely emitted local groups"
          let output = work </> ("candidate-current-originals-" ++ show expected)
              env = prHscEnv result
          createDirectoryIfMissing True output
          originals <- newOriginalInterfaceArtifacts env (pprFinalizedModules reused)
            (retainedOriginalInterfaces reused) output
          products <- prepareOriginalProducts (pprNativeInputBasis reused) env
            (compilationScope <$> preparedExactCompilation reused) (pprProductInterfaces reused)
            context supported (pprModules reused)
          issuedProducts <- admitCurrentOriginalProducts originals output reused products
          when (expected == 42) $ do
            candidatePrior <- writeCertifiedSegmentProducts [] mempty [work] originals (output </> "staged") reused issuedProducts
            let overlap = Set.fromList (Map.elems actual) `Set.intersection` stagedOriginalBinders candidatePrior
                crossedOverlap = overlap `Set.intersection` stagedOriginalBinders sourcePrior
            unless (not (Set.null overlap) && not (Set.null crossedOverlap)) $
              fail "native compatibility control lacks genuine shared symbols"
            validateStagedNativeInputs candidatePrior (pprNativeInputBasis reused)
            unless (not (Set.null (Set.fromList (Map.elems (pprOriginalBindings exactPrepared)) `Set.intersection` overlap))) $
              fail "exact overlap control lacks the genuine shared native symbols"
            validateStagedNativeInputs candidatePrior
              (pprNativeInputBasis exactPrepared)
            let shared = Set.findMin crossedOverlap
            sourceInventory <- maybe (fail "source lost its actual HOME inventory") pure
              (preparedCurrentOriginalInventory sourceAdmitted)
            candidateInventory <- maybe (fail "candidate lost its actual HOME inventory") pure
              (preparedCurrentOriginalInventory issuedProducts)
            let demand inventory = either (fail . show) pure (requiredAdmittedOriginalPackageDemand
                  (currentNativeInventory inventory) Set.empty [ExternalOriginalReference shared])
                candidateGroupsDefiningShared = Set.fromList
                  [(candidateUnit input,candidateModule input,candidateGroupOrdinal group)
                  | input <- pprAcceptedCandidates reused, group <- candidateGroups input, shared `elem` candidateGroupBinders group]
            sourceDemand <- demand sourceInventory
            candidateDemand <- demand candidateInventory
            unless (not (Set.null (candidateGroupsDefiningShared `Set.intersection` originalExternalHomeGroups sourceDemand))
                && Set.null (candidateGroupsDefiningShared `Set.intersection` originalExternalHomeGroups candidateDemand)) $
              fail "candidate and source did not put the shared binder in distinct native products"
            refused <- try (validateStagedNativeInputs sourcePrior (pprNativeInputBasis reused))
              :: IO (Either NativeInventoryError ())
            unless (case refused of Left (PriorNativeInputConflict _) -> True; _ -> False) $
              fail "native basis accepted equal symbols with incompatible certified owners"
          inventory <- maybe (fail "candidate original admission did not issue an inventory") pure
            (preparedCurrentOriginalInventory issuedProducts)
          targetScope <- either (fail . show) pure (targetProjectionScope (currentNativeInventory inventory)
            (ExecutableOutputRoots (projectionEntry context) [] (Set.toAscList supported)))
          let imported = targetOriginalBindings targetScope
          unless (Map.isSubmapOf actual imported
              && projectionEntry context `Set.notMember` Set.fromList (Map.elems imported)
              && Set.fromList (Map.elems actual) `Set.isSubsetOf` currentOriginalBinders inventory) $
            fail "current original issuer dropped native imports or imported the fresh entry group"
        _ -> fail "native candidate retention discarded its actual GHC executable"
      putStrLn ("candidate GHC load evidence: expected=" ++ show expected
        ++ " accepted=" ++ show accepted ++ " fresh=" ++ show fresh
        ++ " executable_demand=" ++ show (counterValues "candidate_executable_required" diagnostics)
        ++ " helper_frontends=" ++ show helperFrontends)
  putStrLn "candidate GHC load: original native reuse, actual quoter execution and source A/B/A passed"

-- A dependency's dormant metadata must not become the next target's capture.
targetCapturePromotionHistory :: IO ()
targetCapturePromotionHistory = withTiming $
  forM_ [False,True] $ \deferred ->
  forM_ [GeneralCompile,CertifyHomeProductsCompile] $ \purpose -> withScratch $ \work -> do
    forM_ ["TargetCaptureDependency.hs","TargetCaptureImporter.hs"] $ \file ->
      copyFile ("test-source-boot/fixtures" </> file) (work </> file)
    session <- if deferred then do
      scope <- writeGenuineEmptyMetadataScope work
      pure (Just emptySessionScope {ssRoot=work,ssExactScope=Just scope})
      else pure Nothing
    let dependency = mkModuleName "TargetCaptureDependency"
        check expected prepared = do
          let result = pprPipelineResult prepared
              pins = [(checkedPinKey pin,checkedPinType pin) | pin <- prCheckedBinderPins result]
          unless (prCapturedType result == Just expected
              && pins == [("__tidepool_cell_pin_0_value",expected)]
              && fmap renderType (prResultType result) == Just expected) $
            fail ("target capture changed: " ++ show (prCapturedType result,pins,fmap renderType (prResultType result)))
        checkRoute name diagnostics = do
          let canonical = "tidepool-canonical-frontend module=" ++ name
          unless ((canonical `elem` lines diagnostics) /= deferred) $
            fail ("target capture history did not exercise selected frontend: " ++ name)
    withResidentPipelineSelected [work] $ \compile -> do
      (importer,importerDiagnostics) <- captureDiagnostics $
        compile (PreparedProducts Nothing) Set.empty purpose session
          (work </> "TargetCaptureImporter.hs") [work] Nothing
      check "Bool" importer
      checkRoute "TargetCaptureImporter" importerDiagnostics
      unless (Map.member dependency (pprFinalizedModules importer)) $
        fail "target capture history did not compile its dependency"
      (promoted,promotedDiagnostics) <- captureDiagnostics $
        compile (PreparedProducts Nothing) Set.empty purpose session
          (work </> "TargetCaptureDependency.hs") [work] Nothing
      check "Int" promoted
      check "Bool" importer
      checkRoute "TargetCaptureDependency" promotedDiagnostics
      unless (Map.member dependency (pprFinalizedModules promoted)) $
        fail "promoted target did not finalize fresh capture"
    putStrLn ("target capture promotion passed; deferred=" ++ show deferred)

-- Native signature resolution and the current generated type-slot consumer.
nativeCheckedSignaturesTest :: IO ()
nativeCheckedSignaturesTest = withScratch $ \work -> do
  let target = work </> "CheckedNativeSignatures.hs"
  forM_ ["CheckedNativeTypeOwner.hs", "CheckedNativeSignatures.hs"] $ \file ->
    copyFile ("test-source-boot/fixtures" </> file) (work </> file)
  libdir <- getLibdir
  withResidentPipelineSelected [work] $ \compile -> do
    checked <- compile CheckedEnvironment Set.empty GeneralCompile Nothing target [work] Nothing
    let original = Map.fromList
          [(getOccString identifier, idType identifier)
          | identifier <- typeEnvIds (tcg_type_env (crTargetTcGblEnv checked))
          , "__tidepool_cell_pin_" `isPrefixOf` getOccString identifier]
    unless (Map.size original == 7) (fail "native signature fixture lost a case")
    signatures <- forM (Map.toList original) $ \(key, ty) -> do
      signature <- captureCheckedSignature (crHscEnv checked) key ty
      pure (key, signature { signaturePresentation = "not Haskell syntax !!!" })
    summary <- case [summary | ModuleNode _ summary <- mgModSummaries' (hsc_mod_graph (crHscEnv checked))
      , ms_mod_name summary == mkModuleName "CheckedNativeSignatures"] of
      [value] -> pure value
      _ -> fail "native signature target summary missing"
    runGhc (Just libdir) $ do
      setSession (crHscEnv checked)
      -- This component checks annotation of actual GHC parses. Syntax DATA
      -- does not issue a Prepared admission or source/interface permission.
      let matchedNative :: ParsedModule -> IO NativeParsedModule
          matchedNative actual = do
            captured <- either (fail . show) pure (captureImportSyntax (pm_parsed_source actual))
            driver <- either (fail . show) pure (matchDriverImports captured actual)
            pure (unannotatedModule (beginImportRefinement driver))
      liftIO $ forM_ signatures $ \(key,signature) -> do
        (resolved,_) <- resolveCheckedSignature (crHscEnv checked) signature
        expected <- maybe (fail "native signature lost its original type") pure (Map.lookup key original)
        unless (eqType expected resolved) (fail ("native signature changed exact type: " ++ key))
      let damaged = [signature {signatureNames=[]} | (_,signature) <- signatures
            , not (null (signatureNames signature))]
      liftIO $ when (null damaged) (fail "native signature fixture lacks a Name-inventory refusal control")
      liftIO $ forM_ damaged $ \signature -> do
        refused <- try (void (readNativeAnnotations (crHscEnv checked) Nothing (Just signature)))
          :: IO (Either SomeException ())
        unless (case refused of Left _ -> True; Right _ -> False)
          (fail "native signature admitted a substituted Name inventory")
      let inputSignature = lookup "__tidepool_cell_pin_0_nominal" signatures
          inputType = Map.lookup "__tidepool_cell_pin_0_nominal" original
      signature <- maybe (fail "native nominal signature missing") pure inputSignature
      expected <- maybe (fail "native nominal type missing") pure inputType
      let parseSlot body = do
            liftIO (writeFile target ("module CheckedNativeSignatures where\n" ++ body))
            parseModule (summary { ms_hspp_buf = Nothing, ms_hspp_file = target
                , ms_hspp_opts = wopt_set (ms_hspp_opts summary) Opt_WarnMissingSignatures })
              >>= liftIO . matchedNative
      slot <- parseSlot (unlines
        [ "import qualified Data.Maybe as DemandMaybe (Maybe(..))"
        , "import qualified Data.List as DemandList (sort)"
        , "__result :: TidepoolActivationInput"
        , "__result = undefined"
        , "warningProbe = ()"
        ])
      -- Demand renaming and final checking consume the SAME resolved native
      -- product. The raw placeholder must fail before that annotation.
      let nominalOwners = Set.singleton ("main","CheckedNativeTypeOwner")
      inputSlots <- liftIO (readNativeAnnotations (crHscEnv checked) Nothing (Just signature))
      liftIO $ unless (nativeAnnotationHomeOwners inputSlots == nominalOwners)
        (fail "observation input did not isolate its nominal HOME type owner")
      nativeSlots <- liftIO (resolveNativeAnnotations (crHscEnv checked) inputSlots)
      native <- liftIO (annotateNativeModule nativeSlots slot)
      source <- liftIO (readFile target)
      let slotFlags = ms_hspp_opts (pm_mod_summary (nativeParsedModule slot))
      recipe <- liftIO (generatedCheckingTemplateRecipe slotFlags (CheckedTemplateImports [] [])
        source source target "CheckedNativeSignatures" >>= either fail pure)
      captured <- liftIO (captureGeneratedScaffoldSource recipe target >>= either fail pure)
      capturedImports <- either (liftIO . fail) pure (parseCapturedGeneratedImports slotFlags captured)
      demand <- either (fail . show) pure (prepareModuleDemand capturedImports)
      scope <- liftIO (newSegmentDemandScope (crHscEnv checked) (Map.empty :: Map.Map String ()))
      rawDemand <- liftIO (moduleInputOccurrences (crHscEnv checked) scope demand)
      liftIO $ unless (case rawDemand of Left _ -> True; _ -> False)
        (fail "raw native type placeholder unexpectedly passed demand renaming")
      annotatedDemand <- liftIO (annotateModuleDemand nativeSlots demand)
      let sameQualifier NoRawPkgQual NoRawPkgQual = True
          sameQualifier (RawPkgQual left) (RawPkgQual right) = sl_fs left == sl_fs right
          sameQualifier _ _ = False
          sameRequest (leftName,leftQualifier,leftBoot) (rightName,rightQualifier,rightBoot) =
            leftName == rightName && sameQualifier leftQualifier rightQualifier && leftBoot == rightBoot
          importsBefore = moduleImportRequests demand
          importsAfter = moduleImportRequests annotatedDemand
      liftIO $ do
        capturedOwner <- evaluate capturedImports >>= makeStableName
        demandOwner <- evaluate (moduleDemandCapturedImports demand) >>= makeStableName
        annotatedOwner <- evaluate (moduleDemandCapturedImports annotatedDemand) >>= makeStableName
        unless (capturedOwner == demandOwner && demandOwner == annotatedOwner
            && map (\(owner,_,_) -> moduleNameString owner) importsBefore == ["Data.Maybe","Data.List"]
            && length importsBefore == length importsAfter
            && and (zipWith sameRequest importsBefore importsAfter))
          (fail "native demand annotation changed its actual captured owner or ordered import requests")
      demanded <- liftIO (moduleInputOccurrences (crHscEnv checked) scope annotatedDemand)
      liftIO $ unless (case demanded of Right [] -> True; _ -> False)
        (fail "resolved native annotation failed demand renaming")
      ((nativeEnvironment, _), nativeDiagnostics) <- liftIO
        (typecheckNativeModuleWithDiagnostics (crHscEnv checked) native)
      liftIO $ unless (not (isEmptyMessages nativeDiagnostics))
        (fail "native typecheck hook dropped missing-signature diagnostics")
      let actualInput = [idType identifier | identifier <- typeEnvIds (tcg_type_env nativeEnvironment)
            , getOccString identifier == "__result"]
      liftIO $ unless (case actualInput of [ty] -> eqType expected ty; _ -> False)
        (fail "native host slot lost its nominal owner without a source import")
      nativeEnvironmentOwner <- getSession
      details <- liftIO (mkBootModDetailsTc (hsc_logger nativeEnvironmentOwner) nativeEnvironment)
      interface <- liftIO (mkIfaceTc nativeEnvironmentOwner Sf_None details summary Nothing nativeEnvironment)
      let ownerUsage UsageHomeModule { usg_mod_name = owner, usg_unit_id = unit } =
            moduleNameString owner == "CheckedNativeTypeOwner" && unitIdString unit == "main"
          ownerUsage _ = False
          sourceImports = Map.keys (imp_mods (tcg_imports nativeEnvironment))
      liftIO $ unless (any ownerUsage (mi_usages interface)
          && all ((/= "CheckedNativeTypeOwner") . moduleNameString . moduleName) sourceImports)
        (fail "native type owner lacks GHC usage evidence or acquired a source import")
      forM_ ["Int", "Missing.TidepoolActivationInput", "(TidepoolActivationInput, TidepoolActivationInput)"] $ \bad -> do
        malformed <- parseSlot ("__result :: " ++ bad ++ "\n__result = undefined\n")
        refusedSlot <- liftIO (try (rewriteHostInputType (crHscEnv checked) signature malformed)
          :: IO (Either SomeException NativeParsedModule))
        liftIO $ unless (case refusedSlot of Left _ -> True; Right _ -> False)
          (fail "host input admitted a missing, qualified or duplicated native slot")
      -- A request carries native reply/progress leaves independently of their
      -- presentation. Neither nominal owner is introduced as a source import.
      reply <- liftIO (captureCheckedSignature (crHscEnv checked) "request-reply" expected)
      progressType <- maybe (fail "native progress fixture missing") pure
        (Map.lookup "__tidepool_cell_pin_6_tuple" original)
      progress <- liftIO (captureCheckedSignature (crHscEnv checked) "request-progress" progressType)
      let requestBody replySlot progressSlot = unlines
            ([ "sessionReply :: " ++ replySlot
             , "sessionReply = undefined"
             , "respond :: " ++ replySlot ++ " -> ()"
             , "respond _ = ()"
             ] ++ case progressSlot of
               Nothing -> []
               Just slotName -> ["reportProgress :: " ++ slotName ++ " -> ()", "reportProgress _ = ()"])
          presentationOnly nativeSignature = nativeSignature
            { signaturePresentation = "this is deliberately not a Haskell type" }
      forM_ [Nothing, Just progress] $ \maybeProgress -> do
        let contract = RequestTypeSignatures (presentationOnly reply) (presentationOnly <$> maybeProgress)
            progressSlot = "TidepoolRequestProgress" <$ maybeProgress
        liftIO $ do
          let roots recipe = nativeAnnotationHomeOwners <$> readNativeAnnotations (crHscEnv checked)
                (Just (recipe,contract)) Nothing
          active <- roots ActorReplyHelpers
          dormant <- roots NoRequestHelpers
          unless (active == nominalOwners && Set.null dormant)
            (fail "native slot TYPE demand confused request custody with the generated helper recipe")
        requestParsed <- parseSlot (requestBody "TidepoolRequestReply" progressSlot)
        requestNative <- liftIO (rewriteRequestTypes (crHscEnv checked) ActorReplyHelpers contract requestParsed)
        requestChecked <- typecheckNativeModule requestNative
        let (requestEnvironment, _) = tm_internals_ requestChecked
            replyTypes = [idType identifier | identifier <- typeEnvIds (tcg_type_env requestEnvironment)
              , getOccString identifier == "sessionReply"]
        liftIO $ unless (case replyTypes of [ty] -> eqType expected ty; _ -> False)
          (fail "request annotation reconstructed a type from presentation")
      let plainContract = RequestTypeSignatures reply Nothing
      forM_ [plainContract, RequestTypeSignatures reply (Just progress)] $ \contract -> do
        noHelpers <- parseSlot "__result :: Int\n__result = 0\n"
        rewritten <- liftIO (rewriteRequestTypes (crHscEnv checked) NoRequestHelpers contract noHelpers)
        _ <- typecheckNativeModule rewritten
        composed <- liftIO (rewriteRequestTypes (crHscEnv checked) NoRequestHelpers contract native)
        liftIO $ unless (nameSetElemsStable (nativeTypeUses composed)
            == nameSetElemsStable (nativeTypeUses native))
          (fail "helper-free request transform dropped native input dependency uses")
        composedChecked <- typecheckNativeModule composed
        let (composedEnvironment, _) = tm_internals_ composedChecked
            composedTypes = [idType identifier | identifier <- typeEnvIds (tcg_type_env composedEnvironment)
              , getOccString identifier == "__result"]
        liftIO $ unless (case composedTypes of [ty] -> eqType expected ty; _ -> False)
          (fail "helper-free request transform lost the prior native input type")
        forM_ [requestBody "TidepoolRequestReply" Nothing
              ,"__result :: TidepoolRequestProgress\n__result = undefined\n"] $ \body -> do
          malformed <- parseSlot body
          refused <- liftIO (try (rewriteRequestTypes (crHscEnv checked) NoRequestHelpers contract malformed)
            :: IO (Either SomeException NativeParsedModule))
          liftIO $ unless (case refused of Left _ -> True; Right _ -> False)
            (fail "helper-free source recipe admitted a reserved request slot")
      let rejectedBodies =
            [ requestBody "Int" Nothing
            , requestBody "Missing.TidepoolRequestReply" Nothing
            , requestBody "(TidepoolRequestReply, TidepoolRequestReply)" Nothing
            , requestBody "TidepoolRequestReply" (Just "TidepoolRequestProgress")
            ]
      forM_ rejectedBodies $ \body -> do
        malformed <- parseSlot body
        refusedRequest <- liftIO (try (rewriteRequestTypes (crHscEnv checked) ActorReplyHelpers plainContract malformed)
          :: IO (Either SomeException NativeParsedModule))
        liftIO $ unless (case refusedRequest of Left _ -> True; Right _ -> False)
          (fail "request recipe admitted missing, qualified, duplicated or unauthorized native slots")
  putStrLn "native checked signatures: 7 shapes, source-free nominal slot and authority/slot refusals passed"

originalHomeThinInterfaceTest :: IO ()
originalHomeThinInterfaceTest = originalThinInterfaceTest OriginalHomeThinInput

packageOnlyThinInterfaceTest :: IO ()
packageOnlyThinInterfaceTest = originalThinInterfaceTest PackageTextThinInput

wiredInPackageThinInterfaceTest :: IO ()
wiredInPackageThinInterfaceTest = originalThinInterfaceTest PackageUnitThinInput

data ThinInputFixture = OriginalHomeThinInput | PackageTextThinInput | PackageUnitThinInput
  deriving Eq

-- Compile once to obtain genuine original authority, then remove the source.
-- The only operation below that removal is the native interface transaction.
originalThinInterfaceTest :: ThinInputFixture -> IO ()
originalThinInterfaceTest inputFixture = withTiming $ withScratch $ \work -> do
  let source = work </> "HostActivationOwner.hs"
      output = work </> "thin-output"
      manifest = work </> "thin-offer.cbor"
      packageOnly = inputFixture /= OriginalHomeThinInput
  case inputFixture of
    OriginalHomeThinInput -> copyFile "test-source-boot/fixtures/HostActivationOwnerOriginal.hs" source
    PackageTextThinInput -> writeFile source (unlines
      ["module HostActivationOwner where", "import Data.Text (Text)"
      ,"__result :: Text", "__result = undefined"])
    PackageUnitThinInput -> writeFile source (unlines
      ["module HostActivationOwner where", "__result :: ()", "__result = ()"])
  original <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty GeneralCompile Nothing source [work] Nothing
  let pipeline = pprPipelineResult original
  ty <- maybe (fail "thin fixture has no native input type") pure (prResultType pipeline)
  raw <- captureCheckedTypeWitness (prHscEnv pipeline) ty
    >>= maybe (fail "thin fixture has no canonical input witness") pure
  originals <- newOriginalInterfaceArtifacts (prHscEnv pipeline) (pprFinalizedModules original) [] work
  sealed <- sealCheckedTypeWitness originals raw
    >>= maybe (fail "thin fixture input witness is unsealed") pure
  offered <- maybe (fail "thin fixture cannot encode sealed witness") (pure . toStrictByteString)
    (encodeCheckedTypeWitness sealed)
  witnessTerm <- term offered
  signature <- either (fail . show) (pure . snd)
    (deserialiseFromBytes (decodeListLen >> decodeString >> decodeString >> decodeCheckedSignature)
      (BSL.fromStrict offered))
  when (inputFixture == PackageUnitThinInput) $ withExactInterfaceTransaction [] $ \operations ->
    runExactInterfaceOperation operations $ \environment -> do
      void (resolveCheckedSignature environment signature)
      external <- hscEPS environment
      owner <- case witnessTerm of
        TList [_,_,_,_,TList [TList [TString unit,TString name,_]]] ->
          pure (mkModule (stringToUnit (T.unpack unit)) (mkModuleName (T.unpack name)))
        _ -> fail "unit fixture does not have one original package owner"
      unless (isNothing (lookupModuleEnv (eps_PIT external) owner))
        (fail "unit fixture did not exercise signature resolution without a loaded package interface")
      putStrLn ("thin unit fixture: unresolved original interface owner="
        ++ unitString (moduleUnit owner) ++ ":" ++ moduleNameString (moduleName owner))
  fixture <- capturePreparedFixture work original
  scopePath <- writeGenuineMetadataScope work ["HostActivationOwner" | not packageOnly] fixture
  scope <- readExactScope scopePath >>= either fail pure
  removeFile source
  createDirectory output
  let producer = scopeProducerSha256 scope
      input = HostBindingInterfaceInput producer (replicate 64 'a') 71 "sessionInput"
        signature scopePath output (OriginalLiveInput offered)
      emitUnder boundManifest afterAdmission supplied = do
        BS.writeFile manifest (encodeHostBindingInterface supplied)
        args <- case workerRequestFromArgv (workerArgv
          [Input manifest, SessionArtifacts boundManifest, DeclarationJoin manifest
          ,DeclarationJoinOut (work </> "thin-receipt.cbor")]) of
          Right (Just args) -> pure args
          other -> fail ("invalid bound host interface fixture request: " ++ show other)
        withResidentCompilerScopes [] $ \runScope -> runScope (pure ()) $ \compiler ->
          (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest args) >=> finishCompletion) $ \bound -> do
            admitted <- maybe (fail "thin fixture has no bound exact scope") pure
              (boundRequestExactScope bound)
            afterAdmission admitted
            operation <- readDeclarationOperation manifest
            withBoundExactInterfaceTransaction bound $ \operations ->
              case operation of
                EmitHostBindingInterface offeredInput -> emitHostBindingInterface operations admitted offeredInput
                _ -> fail "thin fixture decoded another declaration operation"
      emitWith = emitUnder scopePath
      emit generation purpose supplied = emitWith (const (pure ()))
        (input {hostInterfaceGeneration=generation,hostInterfacePurpose=purpose,hostInterfaceSignature=supplied})
      replace index value values = take index values ++ [value] ++ drop (index + 1) values
      encoded = toStrictByteString . encodeTerm
      refuseOffer value = do
        BS.writeFile manifest value
        refused <- try (readDeclarationOperation manifest) :: IO (Either IOException DeclarationOperation)
        unless (case refused of Left _ -> True; Right _ -> False)
          (fail "thin offer admitted malformed or legacy authority")
  BS.writeFile manifest (encodeHostBindingInterface input)
  decoded <- readDeclarationOperation manifest
  unless (decoded == EmitHostBindingInterface input) (fail "thin offer lost original payload bytes")
  offerFields <- term (encodeHostBindingInterface input) >>= \case
    TList values -> pure values
    _ -> fail "thin offer is not a row"
  forM_ [replace 1 (TString "1") offerFields
        ,take 9 offerFields
        ,replace 9 (TList [TString "unknown"]) offerFields
        ,replace 9 (TList [TString "host-built", TBytes offered]) offerFields
        ,replace 9 (TList [TString "original-live-input"]) offerFields
        ,replace 9 (TList [TString "original-live-input", TBytes (BS.replicate (4 * 1024 * 1024 + 1) 0)]) offerFields] $
    refuseOffer . encoded . TList
  refuseOffer (encodeHostBindingInterface input <> BS.singleton 0)
  refuseOffer (BS.pack [0x98, 10] <> BS.drop 1 (encodeHostBindingInterface input))
  case witnessTerm of
    TList values -> do
      let badNative = signature { signatureInterface = signatureInterface signature <> BS.singleton 0 }
      badSignature <- term (toStrictByteString (encodeCheckedSignature badNative))
      requireUserError "original signature authentication" "original input witness native signature differs from offer"
        (emit 72 (OriginalLiveInput (encoded (TList (replace 2 badSignature values)))) signature)
      case values !! 3 of
        TBytes shape -> do
          shapeTerm <- term shape
          altered <- case shapeTerm of
            TList [tag, owner, TList arguments] -> pure (TList [tag, owner, TList (arguments ++ [TList [tag, owner, TList arguments]])])
            _ -> fail "thin fixture has no nominal canonical structure"
          let mismatch = encoded (TList (replace 3 (TBytes (encoded altered)) values))
          requireUserError "same owner different structure" "original input type structure or original interface seals differ from offer"
            (emit 76 (OriginalLiveInput mismatch) signature)
          case (shapeTerm, values !! 4) of
            (TList [tag,TList owner,arguments], TList seals)
              | TString unit:TString name:_ <- owner -> do
                  let changedName = TString (name <> "AlteredOwner")
                      changedShape = TList [tag,TList (replace 1 changedName owner),arguments]
                      changeSeal (TList seal)
                        | take 2 seal == [TString unit,TString name] = TList (replace 1 changedName seal)
                      changeSeal seal = seal
                      changed = encoded (TList (replace 4 (TList (map changeSeal seals))
                        (replace 3 (TBytes (encoded changedShape)) values)))
                  either fail pure (validateCheckedTypeWitnessBytes changed)
                  requireUserError "different original owner" "original input type structure or original interface seals differ from offer"
                    (emit 77 (OriginalLiveInput changed) signature)
            _ -> fail "thin fixture has no canonical owner to alter"
        _ -> fail "thin fixture canonical structure is not bytes"
      case values !! 4 of
        TList (TList seal : seals) -> do
          let mismatched = TList (replace 4 (TList (TList (replace 2 (TString (T.replicate 64 "0")) seal) : seals)) values)
          requireUserError "original interface seals" "original input type structure or original interface seals differ from offer"
            (emit 73 (OriginalLiveInput (encoded mismatched)) signature)
          let missing = encoded (TList (replace 4 (TList seals) values))
          unless (case validateCheckedTypeWitnessBytes missing of Left _ -> True; Right _ -> False)
            (fail "canonical witness admitted missing owner seals")
        _ -> fail "thin fixture has no original nominal owner seals"
      let surrogate = TList (replace 4 (TList [])
            (replace 3 (TBytes (encoded (TList [TString "literal", TString "char", TInt 0xd800]))) values))
      forM_ [offered <> BS.singleton 0, BS.pack [0x98, 5] <> BS.drop 1 offered
            ,encoded (TList (replace 1 (TString "2") values)), encoded surrogate] $ \invalid ->
        unless (case validateCheckedTypeWitnessBytes invalid of Left _ -> True; Right _ -> False)
          (fail "canonical witness admitted a malformed envelope")
    _ -> fail "thin fixture witness is not a row"
  requireUserError "original producer" "host interface producer differs from exact scope"
    (emitWith (const (pure ())) (input {hostInterfaceProducer=replicate 64 '0',hostInterfaceGeneration=74}))
  requireUserError "bound manifest" "host interface manifest differs from bound exact scope"
    (emitWith (const (pure ())) (input {hostInterfaceScope=work </> "other-scope.cbor",hostInterfaceGeneration=78}))
  let otherScope = work </> "other-bound-scope.cbor"
  copyFile scopePath otherScope
  requireUserError "another bound scope" "host interface manifest differs from bound exact scope"
    (emitUnder otherScope (const (pure ())) (input {hostInterfaceGeneration=79}))
  unless packageOnly $
    requireUserError "host-builder authority" "checked signature has no authenticated host representation: not a host type"
      (emit 75 HostBuilt signature)
  when (inputFixture == PackageTextThinInput) $ do
    (built, builtPurpose) <- emit 80 HostBuilt signature
    unless (isJust (bbHostAuthority built) && builtPurpose == HostBuilt)
      (fail "host-built thin interface lost its checked representation authority")
  ((binder, issued), acquisitionDiagnostics) <- captureDiagnostics $
    emitWith (\admitted -> forM_ (Set.toList (Set.fromList
      [exactPath iface | (iface,_,_) <- scopeInterfaces admitted])) removeFile) input
  unless (length (counterValues ("hash_bytes.scope_metadata." ++ scopeRequestSha256 scope) acquisitionDiagnostics) == 1)
    (fail "bound host interface did not consume its single admitted scope acquisition")
  unless (isNothing (bbHostAuthority binder)) (fail "original live input acquired host-builder authority")
  fresh <- case issued of
    OriginalLiveInput bytes -> pure bytes
    HostBuilt -> fail "original live input returned a host-built receipt"
  either fail pure (validateCheckedTypeWitnessBytes fresh)
  freshTerm <- term fresh
  unless (case (witnessTerm, freshTerm) of
    (TList offeredFields, TList freshFields) -> drop 3 offeredFields == drop 3 freshFields
    _ -> False) (fail "thin issuer changed original canonical structure or seals")
  let bindingPaths generation = let path = sessionHiPath output (SessionModule ValMod (Generation generation))
        in [path, path ++ ".packages", path ++ ".requirements"]
      expectedOutputs = concatMap bindingPaths
        ([71] ++ [80 | inputFixture == PackageTextThinInput])
  forM_ expectedOutputs $ \file ->
    doesFileExist file >>= \exists -> unless exists (fail "thin issuer omitted an interface companion")
  outputs <- filesAt output
  unless (sort outputs == sort expectedOutputs)
    (fail "thin issuer emitted products beyond the native interface companions")
  forM_ [72,73,74,75,76,77,78,79] $ \generation -> do
    exists <- doesFileExist (sessionHiPath output (SessionModule ValMod (Generation generation)))
    when exists (fail "refused thin interface published a binding")
 where
  term bytes = either (fail . show) (pure . snd)
    (deserialiseFromBytes decodeTerm (BSL.fromStrict bytes))
  filesAt directory = do
    entries <- listDirectory directory
    fmap concat $ forM entries $ \entry -> do
      let path = directory </> entry
      nested <- doesDirectoryExist path
      if nested then filesAt path else pure [path]

hostActivationPurposeTest :: Maybe FilePath -> IO ()
hostActivationPurposeTest destination = withScratch $ \work -> do
  let previewMarker = "{{ACTIVATION_PREVIEW}}"
      template = "preview = " ++ previewMarker ++ "\n__result = do {\n{{TURN_STMT}}\n}\n"
      literalInput = "sessionInput <- pure \"" ++ previewMarker ++ "\""
  replaced <- either fail pure (replaceTemplateMarker previewMarker "opaque" template)
  unless (literalInput `isInfixOf` spliceTemplate replaced literalInput "sessionInput"
      && case replaceTemplateMarker previewMarker "opaque" (template ++ previewMarker) of
        Left _ -> True; Right _ -> False) $
    fail "preview replacement rescanned input text or accepted duplicated protected markers"
  let sourcePath = work </> "HostActivationInput.hs"
  inputTemplate <- readFile "test-source-boot/fixtures/HostActivationInput.hs"
  originalSource <- either fail pure (replaceTemplateMarker "{{CHECKED_TYPE}}" "Int" inputTemplate)
  writeFile sourcePath originalSource
  original <- runPipelineSessionSelected CheckedEnvironment Set.empty GeneralCompile Nothing sourcePath [work] Nothing
  inputType <- maybe (fail "host input fixture has no inferred type") pure (crResultType original)
  issuedFields <- writeGenuineEmptyScopeFields work
  authoredPurpose <- readPurposeCodecFixture work [work] CodecInspectionPurpose
  authoredFields <- case authoredPurpose of
    TList values -> pure values
    _ -> fail "production inspection encoder returned another record"
  let authorization = TString "host-activation-input2" : tail authoredFields
  let sha = TString (T.replicate 64 "a")
      empty = TList []
      text = TString . T.pack
      -- These stage/purpose syntax checks wrap a genuinely issued immutable
      -- scope and native GHC signatures; they do not issue execution receipts.
      hostManifest auth = TList (replace 8 (TList auth) issuedFields)
      path = work </> "host-scope.cbor"
      decodeManifest manifest = BS.writeFile path (toStrictByteString (encodeTerm manifest)) >> readExactScope path
      decode = decodeManifest . hostManifest
      replace index value fields = [if ordinal == index then value else field | (ordinal,field) <- zip [0::Int ..] fields]
  forM_ ["host-activation-input1","host-activation-input2","host-input-check1"] $ \legacy -> do
    refused <- decode (text legacy : tail authorization)
    unless (case refused of Left _ -> True; Right _ -> False) $
      fail "retired authored activation purpose was admitted"
  authored <- decodeManifest (TList (replace 8 authoredPurpose issuedFields)) >>= either fail pure
  unless (case scopePurpose authored of ExactInspectionPurpose _ _ -> True; _ -> False) $
    fail "ordinary purpose acquired host authority"
  replySignature <- captureCheckedSignature (crHscEnv original) "request-reply" inputType
  let requestBytes = toStrictByteString (encodeRequestTypeSignatures (RequestTypeSignatures replySignature Nothing))
  requestTerm <- either (fail . show) (pure . snd)
    (deserialiseFromBytes decodeTerm (BSL.fromStrict requestBytes))
  let nativeAuthorization recipe inner = [text "request-types2", requestTerm, text recipe, inner]
  forM_ [NoRequestHelpers,ActorReplyHelpers] $ \recipe -> do
    wrapper <- readRequestTypesCodecFixture work requestBytes recipe Nothing
    requestScope <- decodeManifest (TList (replace 8 wrapper issuedFields)) >>= either fail pure
    unless (scopeRequestTypes requestScope == Just (recipe,RequestTypeSignatures replySignature Nothing)
        && scopePurpose requestScope == NoCheckedPurpose
        && isNothing (scopeIncludePaths requestScope))
      (fail "native request wrapper lost recipe or granted an inner purpose")
    graphFree <- decodeManifest (TList (replace 7 TNull (replace 8 wrapper issuedFields))) >>= either fail pure
    unless (scopeRequestTypes graphFree == scopeRequestTypes requestScope
        && scopePurpose graphFree == NoCheckedPurpose
        && null (scopeExecutionGraphs graphFree) && null (scopeExecutionOwners graphFree))
      (fail "graph-free request wrapper changed native recipe authority")
    legacy <- decodeManifest (TList [text "TPEXACTSCOPE",text "4",sha,sha,empty,empty,empty,wrapper])
    unless (case legacy of Left reason -> "unsupported exact scope" `isInfixOf` reason; Right _ -> False)
      (fail "native request wrapper admitted a legacy scope envelope")
    wrapped <- readRequestTypesCodecFixture work requestBytes recipe
      (Just (toStrictByteString (encodeTerm (TList authorization))))
    wrappedHost <- decodeManifest (TList (replace 8 wrapped issuedFields))
    unless (case wrappedHost of Left _ -> True; Right _ -> False) $
      fail "native request wrapper admitted a retired authored activation purpose"
  forM_ [[text "request-types1",requestTerm,TNull]
        ,nativeAuthorization "unknown" TNull
        ,nativeAuthorization "none" (TList [text "request-types2",requestTerm,text "none",TNull])
        ,nativeAuthorization "actor-reply" (TList (replace 3 (TInt 1) authorization))
        ,nativeAuthorization "none" TNull ++ [TNull]] $ \invalid -> do
    refused <- decode invalid
    unless (case refused of Left _ -> True; Right _ -> False)
      (fail "native request wrapper admitted legacy, malformed or invalid inner authority")
  let checked = original
  initialSignature <- captureCheckedSignature (crHscEnv original) "activation-input" inputType
  reject <- try (void (runPipelineSessionSelected CheckedEnvironment Set.empty
    (HostActivationPreviewCompile initialSignature) Nothing sourcePath [work] Nothing)) :: IO (Either SomeException ())
  unless (case reject of Left reason -> "sealed session admission" `isInfixOf` show reason; Right _ -> False) $
    fail "activation preview compiled without its distinct sealed admission"
  actualInput <- either fail pure (activationPreviewInputType (crTargetTcGblEnv checked))
  originalInterfaces <- newOriginalInterfaceArtifacts (crHscEnv checked) Map.empty [] work
  let witness ty = captureCheckedTypeWitness (crHscEnv checked) ty
        >>= maybe (fail "complete fixture type has no canonical witness") pure
      sealedBytes ty = do
        raw <- witness ty
        sealed <- sealCheckedTypeWitness originalInterfaces raw
          >>= maybe (fail "fixture type witness has no original interface") pure
        maybe (fail "fixture type witness is unsealed") (pure . toStrictByteString) (encodeCheckedTypeWitness sealed)
  mismatchedSource <- either fail pure (replaceTemplateMarker "__activationPreview :: Int" "__activationPreview :: Bool" originalSource)
  writeFile sourcePath mismatchedSource
  mismatched <- runPipelineSessionSelected CheckedEnvironment Set.empty GeneralCompile Nothing sourcePath [work] Nothing
  unless (case activationPreviewInputType (crTargetTcGblEnv mismatched) of Right ty -> eqType ty boolTy; Left _ -> False) $
    fail "pure preview argument depended on an unrelated result binding"
  writeFile sourcePath originalSource
  originalBytes <- sealedBytes inputType
  actualBytes <- sealedBytes actualInput
  signatureTerm <- either (fail . show) (pure . snd) (deserialiseFromBytes decodeTerm
    (BSL.fromStrict (toStrictByteString (encodeCheckedSignature initialSignature))))
  let sourceDigest = SHA.hash (BSC.pack originalSource)
      privateOwner = TList [text "main",text "HostActivationInput"]
      missing = TList [text "main",text "MissingHome"]
      package = TList [text "base",text "Prelude"]
      private = [text "TPCWPRIVATE1",privateOwner,TBytes sourceDigest,empty,empty,empty]
      domain = SHA.hash "original World"
      renderer target origin = [text "host-activation-renderer2",sha,TInt 128,sha,signatureTerm
        ,TBytes originalBytes,empty,TList target,origin,empty]
      admit target = decode (renderer target (TBytes domain))
  accepted <- admit private >>= either fail pure
  unless (case scopePurpose accepted of
      ExactActivationPreviewPurpose preview [] -> previewOriginalTarget preview ==
        PrivatePreviewTarget ("main","HostActivationInput") sourceDigest [] [] []
      _ -> False) (fail "private preview lost its source or target identity")
  unless (scopePreviewSourceDomain accepted == Just domain)
    (fail "private preview lost its issuing World source domain")
  let oldRenderer = text "host-activation-renderer1" : take 7 (tail (renderer private TNull)) ++ [empty]
  forM_ [oldRenderer, renderer private TNull, renderer private (TBytes (BS.take 31 domain))] $ \invalid -> do
    refused <- decode invalid
    unless (case refused of Left _ -> True; Right _ -> False)
      (fail "private preview admitted a missing or malformed source domain")
  let otherDomain = SHA.hash "another World"
  crossed <- decode (renderer private (TBytes otherDomain)) >>= either fail pure
  unless (scopePreviewSourceDomain crossed == Just otherDomain
        && scopeRequestSha256 crossed /= scopeRequestSha256 accepted)
    (fail "World source domain did not participate in the preview request seal")
  staleWorld <- revalidateExactScope (crHscEnv checked) accepted
  unless (case staleWorld of Left reason -> "exact scope request changed" `isInfixOf` reason; Right _ -> False)
    (fail "preview source domain change survived publication revalidation")
  changed <- admit (replace 2 (TBytes (SHA.hash "changed executable")) private) >>= either fail pure
  unless (scopeRequestSha256 changed /= scopeRequestSha256 accepted)
    (fail "private preview source did not participate in its request seal")
  stale <- revalidateExactScope (crHscEnv checked) accepted
  unless (case stale of Left reason -> "exact scope request changed" `isInfixOf` reason; Right _ -> False)
    (fail "private preview source change survived publication revalidation")
  forM_ [ [text "main",text "HostActivationInput"], init private
        , replace 0 (text "TPCWPRIVATE0") private,replace 1 package private
        , replace 1 (TList [text "main",text "Invalid\0Name"]) private
        , replace 2 (TBytes (BS.take 31 sourceDigest)) private
        , replace 3 (TList [missing]) private,replace 3 (TList [package]) private
        , replace 4 (TList [missing]) private,replace 5 (TList [missing]) private
        , replace 4 (TList [privateOwner]) private,replace 5 (TList [package,package]) private
        ] $ \invalid -> do
    refused <- admit invalid
    unless (case refused of Left _ -> True; Right _ -> False)
      (fail "private preview admitted a malformed or unowned dependency")
  forward <- sealedBytes (mkVisFunTyMany intTy boolTy)
  backward <- sealedBytes (mkVisFunTyMany boolTy intTy)
  supply <- mkSplitUniqSupply 'w'
  let (firstUnique, remaining) = takeUniqFromSupply supply
      (secondUnique, _) = takeUniqFromSupply remaining
      alphaVariable unique name = mkTyVar (mkInternalName unique (mkTyVarOcc name) noSrcSpan) liftedTypeKind
      firstVariable = alphaVariable firstUnique "a"
      secondVariable = alphaVariable secondUnique "renamed"
      alphaType variable = mkForAllTy (Bndr variable (Invisible SpecifiedSpec))
        (mkVisFunTyMany (mkTyVarTy variable) (mkTyVarTy variable))
  alphaFirst <- sealedBytes (alphaType firstVariable)
  alphaSecond <- sealedBytes (alphaType secondVariable)
  freeWitness <- captureCheckedTypeWitness (crHscEnv checked) (mkTyVarTy firstVariable)
  unless (isNothing freeWitness) $
    fail "canonical type witness admitted a free type variable"
  let ownerPath = work </> "HostActivationOwner.hs"
      ownerWitness fixture = do
        copyFile ("test-source-boot/fixtures" </> fixture) ownerPath
        produced <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty GeneralCompile Nothing ownerPath [work] Nothing
        let pipeline = pprPipelineResult produced
        ty <- maybe (fail "owner fixture has no input type") pure (prResultType pipeline)
        raw <- captureCheckedTypeWitness (prHscEnv pipeline) ty
          >>= maybe (fail "owner fixture has no canonical witness") pure
        artifacts <- newOriginalInterfaceArtifacts (prHscEnv pipeline) (pprFinalizedModules produced) [] work
        sealed <- sealCheckedTypeWitness artifacts raw
          >>= maybe (fail "owner fixture lacks its original interface") pure
        maybe (fail "owner witness is unsealed") (pure . toStrictByteString) (encodeCheckedTypeWitness sealed)
  originalOwner <- ownerWitness "HostActivationOwnerOriginal.hs"
  changedOwner <- ownerWitness "HostActivationOwnerChanged.hs"
  unless (originalOwner /= changedOwner) $ fail "same original Name ignored changed owner interface"
  forM_ (maybeToList destination) $ \directory -> do
    createDirectoryIfMissing True directory
    forM_ [("original-input.cbor",originalBytes),("preview-input.cbor",actualBytes)
      ,("forward-function.cbor",forward),("backward-function.cbor",backward),("alpha-first.cbor",alphaFirst),("alpha-second.cbor",alphaSecond),("original-owner.cbor",originalOwner),("changed-owner.cbor",changedOwner)] $ \(name,bytes) ->
      BS.writeFile (directory </> name) bytes
  unless (originalBytes == actualBytes && forward /= backward) $
    fail "canonical input witness lost original correspondence or function argument/result order"
  putStrLn "activation preview: retired purpose refusals, native argument authority and canonical witness controls passed"

freshExecutionRecipeTest :: IO ()
freshExecutionRecipeTest = withScratch $ \work -> do
  let source = "module Expr where\nanswer = 42\n"
      supportSource = "module Support where\nvalue = 42\n"
      supportPath = work </> "Support.hs"
      sha = replicate 64 'a'
      identity name = ExecutionSourceIdentity "main" name sha sha sha
      support = identity "Support"
      target = identity "Expr"
      evidence = DependencyEvidence True True
        [DependencySource "@generated-source" (digest (BSC.pack source)),
         DependencySource supportPath (digest (BSC.pack supportSource))]
        [] [] [DependencyModule "main" "Expr" False "@generated-source" [] ProductReady,
               DependencyModule "main" "Support" False supportPath [] ProductReady]
      recipe = ExecutionSourceRecipe sha (Just sha) [work] source
        evidence [ExecutionSourceOwner target True Nothing,ExecutionSourceOwner support True Nothing]
        [] []
      issue value = either (fail . show) (maybe (fail "supported recipe was withheld") pure)
        (issueExecutionSourceRecipe value)
      refused value = case issueExecutionSourceRecipe value of Left _ -> True; _ -> False
  BS.writeFile supportPath (BSC.pack supportSource)
  graph <- issue recipe
  -- The graph envelope is independent of both metadata and authored source.
  -- Reuse this fixed recipe and its compiler evidence; no extra GHC cycle.
  let sourceRecipe value = recipe
        { recipeGeneratedSource=value
        , recipeEvidence=evidence {dependencySources=
            [if dependencySourcePath row == "@generated-source"
              then row {dependencySourceSha256=digest (TE.encodeUtf8 (T.pack value))}
              else row | row <- dependencySources evidence]}}
      largeSource = source ++ replicate (4*1024*1024) ' '
      excessiveSource = replicate (8*1024*1024+1) '\x1f600'
  large <- issue (sourceRecipe largeSource)
  unless (BS.length (executionGraphBytes large) > 4*1024*1024) $
    fail "valid graph above metadata budget was withheld by local recipe issuance"
  unless (case issueExecutionSourceRecipe (sourceRecipe excessiveSource) of
      Right Nothing -> True; _ -> False) $
    fail "local recipe issuer accepted source above its 32 MiB UTF-8 bound"
  (_,graphTerm) <- either (fail . show) pure
    (deserialiseFromBytes decodeTerm (BSL.fromStrict (executionGraphBytes graph)))
  let oversizedSourceGraph = case graphTerm of
        TList fields -> TList [case (index,field) of
          (6,TString _) -> TString (T.pack excessiveSource)
          _ -> field | (index,field) <- zip [0::Int ..] fields]
        other -> other
      oversizedSourceBytes = toStrictByteString (encodeTerm oversizedSourceGraph)
  unless (case decodeExecutionSourceGraph (digest oversizedSourceBytes) oversizedSourceBytes of
      Left reason -> "32 MiB UTF-8 bound" `isInfixOf` reason; _ -> False) $
    fail "authenticated graph decoder accepted source above its UTF-8 bound"
  let reference = ExecutionSourceRef support (executionGraphSha256 graph)
  selected <- either (fail . show) pure (executionSourceProspectiveReferences [graph] [] [reference])
  unless (selected == [reference]) $ fail "fresh supported recipe did not issue exact original"
  -- These owner-level packets exercise contextual search witnesses without
  -- issuing a native certificate or compiling another immutable fixture.
  let firstAbsent = work </> "first-request" </> "Prelude.hs"
      secondAbsent = work </> "second-request" </> "Prelude.hs"
      contextual path = recipe {recipeIncludes=[takeDirectory path,work],recipeEvidence=evidence {
        dependencyModules=[if dependencyModuleName node == "Support"
          then node {dependencyModuleImports=[DependencyImport DependencyUnqualified "Prelude" False Nothing]}
          else node | node <- dependencyModules evidence],
        dependencyResolutions=[DependencyResolution DependencyUnqualified "Prelude" False Nothing [LiteralCandidate path]]}}
  firstContext <- issue (contextual firstAbsent)
  secondContext <- issue (contextual secondAbsent)
  let contexts = [firstContext,secondContext]
      firstRef = reference {executionRefGraph=executionGraphSha256 firstContext}
      secondRef = reference {executionRefGraph=executionGraphSha256 secondContext}
      contextRefs = [firstRef,secondRef]
  sharedContexts <- either (fail . show) pure (executionSourceOriginalClosure contexts contextRefs)
  sharedSupport <- case sharedContexts of
    [value] -> pure value
    _ -> fail "equivalent request contexts did not share one original source owner"
  retainedResolutions <- either (fail . show) pure (executionNodeOriginalResolutions contexts sharedSupport)
  unless (executionNodeOriginalGraphs sharedSupport == Set.fromList (map executionGraphSha256 contexts)
      && Set.fromList (concatMap dependencyResolutionCandidates retainedResolutions)
          == Set.fromList [firstAbsent,secondAbsent]) $
    fail "shared original source lost a request's negative-resolution witnesses"
  unless (case executionNodeOriginalResolutions [firstContext] sharedSupport of
      Left (ExecutionSourceMissing _) -> True; _ -> False) $
    fail "shared original source accepted a missing retained witness context"
  unless (fmap (map dependencyResolutionCandidates)
        (executionNodeOriginalResolutions (firstContext:contexts) sharedSupport)
        == Right (map dependencyResolutionCandidates retainedResolutions)) $
    fail "original witness inventory did not deduplicate identical graphs"
  -- The owned byte primitive cannot pair one body with another body's digest.
  -- Refuse that mismatch at acquisition using two genuine distinct contexts.
  unless (executionGraphSha256 firstContext /= executionGraphSha256 secondContext
      && case decodeExecutionSourceGraph (executionGraphSha256 firstContext)
          (executionGraphBytes secondContext) of Left _ -> True; Right _ -> False) $
    fail "original witness acquisition accepted another context's sealed bytes"
  let changedSource = secondContext {executionGraphEvidence=(executionGraphEvidence secondContext) {
        dependencySources=[if dependencySourcePath row == supportPath
          then row {dependencySourceSha256=replicate 64 'f'} else row
          | row <- dependencySources (executionGraphEvidence secondContext)]}}
      changedNative = secondContext {executionGraphOwners=[if executionOwnerIdentity owner' == support
        then owner' {executionOwnerIdentity=support {executionNativeSha256=replicate 64 'f'}} else owner'
        | owner' <- executionGraphOwners secondContext]}
      changedResolution = secondContext {executionGraphEvidence=(executionGraphEvidence secondContext) {
        dependencyResolutions=[row {dependencyResolutionSelected=Just secondAbsent}
          | row <- dependencyResolutions (executionGraphEvidence secondContext)]}}
  forM_ [(changedSource,secondRef),(changedNative,secondRef {
        executionRefIdentity=support {executionNativeSha256=replicate 64 'f'}})
      ,(changedResolution,secondRef)] $ \(changed,changedRef) ->
    unless (case executionSourceOriginalClosure [firstContext,changed] [firstRef,changedRef] of
        Left (ExecutionSourceConflicting _) -> True; _ -> False) $
      fail "context sharing accepted a different source/native/selected-resolution identity"
  unless (refused recipe {recipeProducer=replicate 64 '0'}
      && refused recipe {recipeOwners=[ExecutionSourceOwner support True Nothing]}
      && refused recipe {recipeExactImports=[(("main","Absent"),[])]}
      && refused recipe {recipeEvidence=evidence {dependencySources=[]}}) $
    fail "issuer admitted an incomplete owner/generated/producer/exact-import proof"
  let legacyRecipe = recipe {recipeOwners=[ExecutionSourceOwner target True Nothing,
        ExecutionSourceOwner support False Nothing]}
  legacy <- issue legacyRecipe
  unavailable <- either (fail . show) pure (executionSourceProspectiveReferences [legacy] []
    [reference {executionRefGraph=executionGraphSha256 legacy}])
  unless (null unavailable) $ fail "source-free legacy owner acquired a current-source recipe"
  promised <- issue legacyRecipe {recipeOwners=[ExecutionSourceOwner target True Nothing,
    ExecutionSourceOwner support False (Just (replicate 64 'b'))]}
  unless (case executionSourceProspectiveReferences [promised] []
      [reference {executionRefGraph=executionGraphSha256 promised}] of Left _ -> True; _ -> False) $
    fail "missing promised original graph became optional unavailability"
  let retainedLegacy = legacy {executionGraphBody=captureArtifactBytes (BS.singleton 99)}
  nested <- issue legacyRecipe {recipeOwners=[ExecutionSourceOwner target True Nothing,
    ExecutionSourceOwner support False (Just (executionGraphSha256 retainedLegacy))]}
  unless (case executionSourceProspectiveReferences [nested,retainedLegacy] []
      [reference {executionRefGraph=executionGraphSha256 nested}] of Left _ -> True; _ -> False) $
    fail "promised original graph lost its strict legacy-capability refusal"
  unless (case executionSourceProspectiveReferences [legacy]
      [reference {executionRefGraph=replicate 64 'b'}] [] of Left _ -> True; _ -> False) $
    fail "unsupported prospective recipe hid corrupt inherited advertised proof"
  let oversized = graph {executionGraphBody=captureArtifactBytes (BS.replicate (executionSourceGraphBytesLimit+1) 0)}
  unless (case decodeExecutionSourceGraph (executionGraphSha256 graph)
      (executionGraphBytes oversized) of Left _ -> True; _ -> False) $
    fail "direct graph decoder admitted an oversized byte envelope"
  putStrLn "fresh execution recipe: issuer, original lineage, shared negative contexts and strict/optional budget controls passed"

finalizedFrontendOnce :: IO ()
finalizedFrontendOnce = withTiming $ withScratch $ \work -> do
  let fixture name = "test-source-boot/fixtures" </> name
      counter = work </> "frontend-counts"
      target = work </> "FinalizedSpliceTarget.hs"
      owner = mkModuleName "FinalizedSpliceOwner"
      unused = mkModuleName "FinalizedSpliceUnused"
      targetOwner = mkModule (stringToUnit "main") (mkModuleName "FinalizedSpliceTarget")
      hasNativeResult expected = any (\(binder,rhs) ->
        nameModule_maybe (idName binder) == Just targetOwner
          && getOccString binder == "result" && containsLiteral expected rhs) . Core.flattenBinds
      containsLiteral expected = \case
        Core.Lit (LitNumber LitNumInt value) -> value == expected
        Core.App function argument -> containsLiteral expected function || containsLiteral expected argument
        Core.Lam _ body -> containsLiteral expected body
        Core.Let binding body -> any (containsLiteral expected . snd) (Core.flattenBinds [binding])
          || containsLiteral expected body
        Core.Case scrutinee _ _ alternatives -> containsLiteral expected scrutinee
          || any (\(Core.Alt _ _ rhs) -> containsLiteral expected rhs) alternatives
        Core.Cast body _ -> containsLiteral expected body
        Core.Tick _ body -> containsLiteral expected body
        _ -> False
      executions expected diagnostics = do
        actual <- lines <$> readFile counter
        require "native splice executions" [("exact-inventory",sort actual == sort expected)]
          diagnostics ("expected=" ++ show expected ++ "\nactual=" ++ show actual)
      capturedCount phase name diagnostics = length
        [line | line <- lines diagnostics, line == "tidepool-canonical-" ++ phase
          ++ " module=" ++ name]
      require :: String -> [(String,Bool)] -> String -> String -> IO ()
      require label checks diagnostics details = unless (all snd checks) $ do
        hPutStrLn stderr (label ++ " assertions=" ++ show checks ++ "\n" ++ details)
        hPutStrLn stderr diagnostics
        fail (label ++ " failed: " ++ show [name | (name,False) <- checks])
      preparedDetails :: PreparedPipelineResult -> String
      preparedDetails prepared =
        "warnings=" ++ show (prWarnings (pprPipelineResult prepared))
        ++ "\nfinalized=" ++ show (map moduleNameString (Map.keys (pprFinalizedModules prepared)))
        ++ "\nprepared=" ++ show (preparedNames prepared)
        ++ "\nfinalized-Core=" ++ showSDocUnsafe (ppr
          [(name,cg_binds (finalizedTidyGuts finalized))
          | (name,finalized) <- Map.toAscList (pprFinalizedModules prepared)])
  forM_ ["FinalizedSpliceOwner.hs", "FinalizedSpliceUnused.hs", "FinalizedSpliceTarget.hs"] $ \name ->
    copyFile (fixture name) (work </> name)
  -- CheckOnly stops before desugaring, where the fixture's incomplete-pattern
  -- warning is issued. Also exercise a warning from native typechecking.
  targetSource <- readFile target
  evaluate (length targetSource) >> writeFile target
    ("{-# OPTIONS_GHC -Wmissing-signatures #-}\n" ++ targetSource
      ++ "\nnativeTypecheckWarning = ()\n")
  bracket (lookupEnv "TIDEPOOL_TEST_FINALIZATION_COUNTER")
    (maybe (unsetEnv "TIDEPOOL_TEST_FINALIZATION_COUNTER")
      (setEnv "TIDEPOOL_TEST_FINALIZATION_COUNTER")) $ \_ -> do
    setEnv "TIDEPOOL_TEST_FINALIZATION_COUNTER" counter
    withResidentPipelineSelected [work] $ \compile -> do
      let run = captureDiagnostics $
            compile (PreparedProducts Nothing) Set.empty GeneralCompile Nothing target [work] Nothing
      (result, diagnostics) <- run
      executions ["owner", "target"] diagnostics
      require "cold finalized frontend"
        [ ("native-result",maybe False (hasNativeResult 42)
            (finalizedCoreBindings targetOwner result))
        , ("warnings",not (null (prWarnings (pprPipelineResult result))))
        , ("provider-owner",Map.member owner (pprFinalizedModules result))
        , ("unused-owner",Map.member unused (pprFinalizedModules result))
        , ("lazy-STG","FinalizedSpliceUnused" `notElem` preparedNames result)
        ] diagnostics (preparedDetails result)
      forM_ ["FinalizedSpliceOwner", "FinalizedSpliceUnused", "FinalizedSpliceTarget"] $ \name ->
        require ("canonical phase for " ++ name)
          [("frontend-once",capturedCount "frontend" name diagnostics == 1)
          ,("finalization-once",capturedCount "finalization" name diagnostics == 1)]
          diagnostics (preparedDetails result)
      writeFile counter ""
      (checked, checkedDiagnostics) <- captureDiagnostics $
        compile CheckedEnvironment Set.empty GeneralCompile Nothing target [work] Nothing
      actual <- lines <$> readFile counter
      require "checked finalized frontend"
        [("target-splice-once",length (filter (== "target") actual) == 1)
        ,("provider-splice-capture",length (filter (== "owner") actual)
          == capturedCount "frontend" "FinalizedSpliceOwner" checkedDiagnostics)
        ,("provider-splice-at-most-once",length (filter (== "owner") actual) <= 1)
        ,("splice-inventory",all (`elem` ["owner", "target"]) actual)
        ,("result-type",isJust (crResultType checked))
        ,("warnings",not (null (crWarnings checked)))]
        checkedDiagnostics ("splices=" ++ show actual ++ "\nresult-type="
          ++ show (fmap renderType (crResultType checked)) ++ "\nwarnings=" ++ show (crWarnings checked))
      -- A changed provider forces a fresh authoritative native frontend; its
      -- splice and the target splice must still each execute once.
      source <- T.pack <$> readFile (fixture "FinalizedSpliceOwner.hs")
      writeFile (work </> "FinalizedSpliceOwner.hs")
        (T.unpack (T.replace "[| 42 :: Int |]" "[| 43 :: Int |]" source))
      writeFile counter ""
      (changed, changedDiagnostics) <- run
      executions ["owner", "target"] changedDiagnostics
      require "changed finalized frontend"
        [("native-result",maybe False (hasNativeResult 43)
            (finalizedCoreBindings targetOwner changed))]
        changedDiagnostics (preparedDetails changed)
  putStrLn "finalized frontend: splice once, native bytecode, warnings and lazy STG passed"

quasiQuoteCodegenTransition :: IO ()
quasiQuoteCodegenTransition = withTiming $ withScratch $ \work -> do
  let fixture name = "test-source-boot/fixtures" </> name
      target = work </> "MetadataQuoteFreeTarget.hs"
      providers = ["MetadataQuoter", "MetadataQuoteSupport"]
      providerExecutable name env = case lookupHpt (hsc_HPT env) (mkModuleName name) of
        Just hmi -> let linkable = hm_linkable hmi
          in isJust (homeMod_bytecode linkable) || isJust (homeMod_object linkable)
        Nothing -> False
      providerObjects result = forM providers $ \name -> do
        finalized <- maybe (fail ("quotation omitted its finalized provider " ++ name)) pure
          (Map.lookup (mkModuleName name) (pprFinalizedModules result))
        evaluate finalized >>= makeStableName
      requireProviderHit stage name diagnostics = do
        let events = [line | line <- lines diagnostics
              , "tidepool-reuse {" `isPrefixOf` line
              , ("\"stage\":\"" ++ stage ++ "\"") `isInfixOf` line
              , "\"unit\":\"main\"" `isInfixOf` line
              , ("\"module\":\"" ++ name ++ "\"") `isInfixOf` line]
        unless (any (isInfixOf "\"decision\":\"hit\"") events
            && not (any (isInfixOf "\"decision\":\"work\"") events)) $
          fail ("executable provider " ++ name ++ " lost its " ++ stage ++ " owner: " ++ diagnostics)
  forM_ ["MetadataQuoteFreeTarget.hs", "MetadataQuoter.hs", "MetadataQuoteSupport.hs"] $ \name ->
    copyFile (fixture name) (work </> name)
  quoteFree <- readFile (fixture "MetadataQuoteFreeTarget.hs")
  quoted <- readFile (fixture "MetadataQuotedTarget.hs")
  let quotedTarget = T.unpack (T.replace "MetadataQuotedTarget" "MetadataQuoteFreeTarget" (T.pack quoted))
  withResidentPipelineSelected [work] $ \compile -> do
    let run = captureDiagnostics $
          compile (PreparedProducts Nothing) Set.empty GeneralCompile Nothing target [work] Nothing
        requireFree label (result, diagnostics) = do
          unless (hasPreparedIntResultLiteral 0 result
              && counterValues "quasiquote_codegen_elided_modules" diagnostics == [2]
              && all (\name -> not (providerExecutable name (prHscEnv (pprPipelineResult result)))) providers) $
            fail (label ++ ": quote-free graph retained executable providers or changed its result")
    run >>= requireFree "cold"
    writeFile target quotedTarget
    (executing, diagnostics) <- run
    unless (hasPreparedIntResultLiteral 42 executing
        && null (counterValues "quasiquote_codegen_elided_modules" diagnostics)
        && all (\name -> providerExecutable name (prHscEnv (pprPipelineResult executing))) providers) $
      fail "warm real quote did not provision and execute its transitive providers"
    originals <- providerObjects executing
    writeFile target quoteFree
    run >>= requireFree "warm after quotation"
    writeFile target quotedTarget
    (repeated,repeatedDiagnostics) <- run
    restored <- providerObjects repeated
    unless (restored == originals
        && hasPreparedIntResultLiteral 42 repeated
        && all (\name -> providerExecutable name (prHscEnv (pprPipelineResult repeated))) providers) $
      fail ("metadata selection discarded completed executable provider Core: " ++ repeatedDiagnostics)
    forM_ providers $ \name -> mapM_ (\stage -> requireProviderHit stage name repeatedDiagnostics)
      ["source_frontend","finalized_core"]
    writeFile target quoteFree
    copyFile (fixture "MetadataQuoteSupportExternalPlugin.hs") (work </> "MetadataQuoteSupport.hs")
    (pluginResult, pluginDiagnostics) <- captureDiagnostics $
      try (compile (PreparedProducts Nothing) Set.empty GeneralCompile Nothing target [work] Nothing)
        :: IO (Either SomeException PreparedPipelineResult, String)
    case pluginResult of
      Left failure
        | "tidepool-quotation-plugin" `isInfixOf` show failure
        , null (counterValues "quasiquote_codegen_elided_modules" pluginDiagnostics) -> pure ()
      _ -> fail "external library plugin input entered quotation elision or bypassed GHC loading"
    copyFile (fixture "MetadataQuoteSupport.hs") (work </> "MetadataQuoteSupport.hs")
    run >>= requireFree "after plugin refusal"
  putStrLn "quasiquote codegen: metadata/executable transitions preserve finalized providers and quoter42; external plugin refusal and recovery passed"

exactTransactionReuse :: IO ()
exactTransactionReuse = withTiming $ withScratch $ \work -> do
  let fixture name = "test-source-boot/fixtures" </> name
      target = work </> "MetadataTarget.hs"
      installOwner = copyFile (fixture "MetadataOwner.hs") (work </> "MetadataOwner.hs")
      frontends diagnostics = length
        [line | line <- lines diagnostics
        , line == "tidepool-canonical-frontend module=MetadataOwner"
          || line == "tidepool-checked module=MetadataOwner target=False"]
      isInt checked = maybe False (`eqType` intTy) (crResultType checked)
      stageEvents stage diagnostics =
        [line | line <- lines diagnostics
        , "tidepool-reuse {" `isPrefixOf` line
        , ("\"stage\":\"" ++ stage ++ "\"") `isInfixOf` line]
      interfaceEvents = stageEvents "interface"
      ownerIdentity prepared = case Map.lookup (mkModuleName "MetadataOwner") (pprFinalizedModules prepared) of
        Just finalized | mi_module (hm_iface (finalizedHomeModInfo finalized)) ==
            mkModule (stringToUnit "main") (mkModuleName "MetadataOwner") ->
          evaluate finalized >>= makeStableName
        _ -> fail "native preparation omitted the exact main:MetadataOwner finalized product"
      requireReuse label diagnostics = unless (frontends diagnostics == 0
          && counterValues "transaction_reused_source_products" diagnostics == [1]) $
        fail (label ++ " did not reuse its completed dependency: " ++ diagnostics)
      isComplete = isInfixOf "\"decision\":\"complete\""
      isNotApplicable = isInfixOf "\"decision\":\"not_applicable\""
      eventContext = fst . T.breakOn ",\"stage\":" . T.pack
      requireCheckedApplicability label diagnostics = do
        requireInterfaceComplete label diagnostics
        forM_ ["prepared_body", "site_witness", "original_recovery", "raw_projection"] $ \stage ->
          case stageEvents stage diagnostics of
            [event] | isNotApplicable event
                , "\"reason\":\"check_only\"" `isInfixOf` event
                , eventContext event == eventContext (last (interfaceEvents diagnostics)) -> pure ()
            _ -> fail (label ++ " did not retain checked-cycle applicability for " ++ stage)
      requireNoApplicability label diagnostics =
        when (any isNotApplicable (lines diagnostics)) $
          fail (label ++ " fabricated checked-cycle applicability")
      requireInterfaceComplete label diagnostics = case interfaceEvents diagnostics of
        [] -> fail (label ++ " omitted interface observation")
        events -> do
          let closures = filter isComplete events
          unless (length closures == 1 && isComplete (last events)
              && all ((== eventContext (last events)) . eventContext) events) $
            fail (label ++ " did not close exactly one interface cycle after its decisions")
  installOwner
  copyFile (fixture "MetadataTarget.hs") target
  scopePath <- writeGenuineEmptyMetadataScope work
  let relocatedPath = work </> "same-empty-scope.cbor"
      scope = emptySessionScope {ssRoot=work,ssExactScope=Just scopePath
        ,ssIncarnation=Just "exact-transaction-reuse"}
      relocated = scope {ssExactScope=Just relocatedPath}
  copyFile scopePath relocatedPath
  admitted <- readExactScope scopePath >>= either fail pure
  originalScopeBytes <- BS.readFile scopePath
  withResidentPipelineSelectedRequests [work] $ \runRequest -> do
    originalIdentity <- runRequest (pure ()) $ \compile -> do
      let check session = compile CheckedEnvironment Set.empty GeneralCompile
            (Just session) target [work] Nothing
          admittedCheck session = compile CheckedEnvironment Set.empty
            (ExactScopeCompile (ExactScopeCompile GeneralCompile admitted) admitted)
            (Just session) target [work] Nothing
          requirePreEntryRefusal label matches operation = do
            (refused,diagnostics) <- captureDiagnostics
              (try operation :: IO (Either SomeException CheckedEnvironmentResult))
            case refused of
              Left reason | matches reason
                  , not (any (\line -> "tidepool-checked module=" `isPrefixOf` line
                    || "tidepool-canonical-frontend module=" `isPrefixOf` line) (lines diagnostics)) -> pure ()
              Left reason -> fail (label ++ " had another refusal: " ++ show reason)
              Right _ -> fail (label ++ " accepted a scope outside its original offer")
      requirePreEntryRefusal "carried scope with another offer path"
        (maybe False isUserError . (fromException :: SomeException -> Maybe IOException))
        (admittedCheck relocated)
      (do
        BS.writeFile scopePath (BS.snoc originalScopeBytes 0)
        requirePreEntryRefusal "manifest changed after metadata admission"
          ((== Just (ExactScopeRequestChanged scopePath)) . fromException) (admittedCheck scope)
        ) `finally` BS.writeFile scopePath originalScopeBytes
      (cold,coldDiagnostics) <- captureDiagnostics (check scope)
      unless (isInt cold && frontends coldDiagnostics == 1) $
        fail "cold exact transaction did not compile its real source dependency"
      requireCheckedApplicability "cold check" coldDiagnostics
      (warm,warmDiagnostics) <- captureDiagnostics (check relocated)
      unless (isInt warm && frontends warmDiagnostics == 0
          && counterValues "transaction_reused_source_products" warmDiagnostics == [1]) $
        fail "identical empty exact scopes repeated a dependency frontend"
      requireCheckedApplicability "warm check" warmDiagnostics
      let scopeMetadataCounter = "hash_bytes.scope_metadata." ++ scopeRequestSha256 admitted
          scopeRevalidationCounter = "hash_bytes.scope_revalidation." ++ scopeRequestSha256 admitted
          observedScopeCounter = "hash_bytes.observed_file." ++ scopeRequestSha256 admitted
      (carried,carriedEvidence,carriedDiagnostics) <- captureDiagnosticsWithCounters
        [(scopeMetadataCounter,1),(scopeRevalidationCounter,1),(observedScopeCounter,2)] (admittedCheck scope)
      -- Carried inputs need no decode. The request envelope is observed once
      -- at preflight and once by the single terminal receipt publication.
      unless (isInt carried && frontends carriedDiagnostics == 0
          && capturedDiagnosticCounterValues carriedEvidence scopeMetadataCounter == Just []
          && fmap length (capturedDiagnosticCounterValues carriedEvidence scopeRevalidationCounter) == Just 1
          && fmap length (capturedDiagnosticCounterValues carriedEvidence observedScopeCounter) == Just 2) $
        fail ("carried admission decoded its manifest again or omitted a compiler proof barrier: " ++ carriedDiagnostics)
      requireCheckedApplicability "carried check" carriedDiagnostics
      mutatingTemplate <- T.pack <$> readFile (fixture "MetadataMutatingScopeTarget.hs")
      let mutatingTarget = work </> "MetadataMutatingScopeTarget.hs"
      writeFile mutatingTarget (T.unpack (T.replace "\"{{SCOPE_MANIFEST}}\""
        (T.pack (show scopePath)) mutatingTemplate))
      receiptsBefore <- sort <$> listDirectory (work </> ".exact-compilations")
      let mutatedScopeSha = artifactSha256 (captureArtifactBytes (BS.snoc originalScopeBytes 0))
      (do
        let observedMutationCounter = "hash_bytes.observed_file." ++ mutatedScopeSha
        (refused,mutationEvidence,mutationDiagnostics) <- captureDiagnosticsWithCounters
          [(scopeRevalidationCounter,1),(observedScopeCounter,1),(observedMutationCounter,1)]
          (try (compile CheckedEnvironment Set.empty (ExactScopeCompile GeneralCompile admitted)
            (Just scope) mutatingTarget [work] Nothing)
            :: IO (Either SomeException CheckedEnvironmentResult))
        case refused of
          Left reason | Just failure <- (fromException reason :: Maybe IOException)
              , isUserError failure
              , "tidepool-checked module=MetadataMutatingScopeTarget target=True" `elem` lines mutationDiagnostics
              , any (\line -> "tidepool-meta-execution " `isPrefixOf` line
                  && "module=\"MetadataMutatingScopeTarget\"" `isInfixOf` line) (lines mutationDiagnostics)
              -- A failed terminal seal emits no successful proof marker, but
              -- it observes the bytes changed by the actual target splice.
              , capturedDiagnosticCounterValues mutationEvidence scopeRevalidationCounter == Just []
              , fmap length (capturedDiagnosticCounterValues mutationEvidence observedScopeCounter) == Just 1
              , fmap length (capturedDiagnosticCounterValues mutationEvidence observedMutationCounter) == Just 1 -> pure ()
          Left reason -> fail ("post-TH manifest mutation had another refusal: " ++ show reason ++ ": " ++ mutationDiagnostics)
          Right _ -> fail "terminal metadata proof accepted an actually mutated manifest"
        mutated <- BS.readFile scopePath
        receiptsAfter <- sort <$> listDirectory (work </> ".exact-compilations")
        unless (mutated == BS.snoc originalScopeBytes 0 && receiptsAfter == receiptsBefore) $
          fail "terminal metadata proof did not observe target TH or published a refused receipt"
        ) `finally` BS.writeFile scopePath originalScopeBytes
      (native,nativeDiagnostics) <- captureDiagnostics $
        compile (PreparedProducts Nothing) Set.empty GeneralCompile (Just scope)
          target [work] Nothing
      unless (hasPreparedIntResultLiteral 42 native
          && frontends nativeDiagnostics == 0
          && counterValues "transaction_reused_source_products" nativeDiagnostics == [1]
          && Map.member (mkModuleName "MetadataOwner") (pprFinalizedModules native)) $
        fail "check to native preparation replayed its dependency or lost original42"
      requireInterfaceComplete "native preparation" nativeDiagnostics
      requireNoApplicability "native preparation" nativeDiagnostics
      identityA <- ownerIdentity native
      copyFile (fixture "MetadataOwnerWithoutInstance.hs") (work </> "MetadataOwner.hs")
      let requireRefusal label = do
            (changed,diagnostics) <- captureDiagnostics (sourceFailureDiagnostics (check scope))
            case changed of
              Left failures | any (\diagnostic -> sourceDiagnosticAt (mkModuleName "MetadataTarget")
                  "No instance for" diagnostic && "Available Int" `isInfixOf` dMessage diagnostic) failures -> pure ()
              Left failures -> fail (label ++ " failed for another reason: " ++ show failures)
              Right _ -> fail (label ++ " borrowed the removed instance")
            unless (not (null (interfaceEvents diagnostics))
                && not (any isComplete (interfaceEvents diagnostics))) $
              fail (label ++ " fabricated an interface completion or omitted partial work")
            requireNoApplicability label diagnostics
      requireRefusal "changed B"
      requireRefusal "repeated refused B"
      installOwner
      (recovered,recoveryDiagnostics) <- captureDiagnostics (check scope)
      unless (isInt recovered) $ fail "restored A lost its Int result type"
      requireReuse "restored A check" recoveryDiagnostics
      requireCheckedApplicability "recovered check" recoveryDiagnostics
      (restored,restoredDiagnostics) <- captureDiagnostics $
        compile (PreparedProducts Nothing) Set.empty GeneralCompile (Just scope)
          target [work] Nothing
      restoredIdentity <- ownerIdentity restored
      unless (restoredIdentity == identityA
          && hasPreparedIntResultLiteral 42 restored) $
        fail "refusal recovery lost the completed A object or native result42"
      requireReuse "restored A native" restoredDiagnostics
      requireInterfaceComplete "restored native preparation" restoredDiagnostics
      requireNoApplicability "restored native preparation" restoredDiagnostics
      pure identityA
    runRequest (pure ()) $ \compile -> do
      (next,nextDiagnostics) <- captureDiagnostics $
        compile CheckedEnvironment Set.empty GeneralCompile (Just relocated)
          target [work] Nothing
      unless (isInt next) $ fail "new request lost the restored Int result type"
      requireReuse "new request A check" nextDiagnostics
      requireCheckedApplicability "new transaction check" nextDiagnostics
      (nextNative,nextNativeDiagnostics) <- captureDiagnostics $
        compile (PreparedProducts Nothing) Set.empty GeneralCompile (Just relocated)
          target [work] Nothing
      nextIdentity <- ownerIdentity nextNative
      unless (nextIdentity == originalIdentity
          && hasPreparedIntResultLiteral 42 nextNative) $
        fail "new request lost the completed A object or native result42"
      requireReuse "new request A native" nextNativeDiagnostics
      requireInterfaceComplete "new request native preparation" nextNativeDiagnostics
      requireNoApplicability "new request native preparation" nextNativeDiagnostics
  putStrLn "exact transaction reuse: completed A survives refused B and request close; repeated B refuses, exact A identity and native42 passed"

-- Cancellation retires the active interpreter transaction, while completed
-- immutable source/Core/preparation owners survive in the resident universe.
exactTransactionCancellation :: IO ()
exactTransactionCancellation = withTiming $ withScratch $ \work -> do
  let fixture name = "test-source-boot/fixtures" </> name
      helperName = mkModuleName "MetadataQuoteSupport"
      helperPath = work </> "MetadataQuoteSupport.hs"
      quoterPath = work </> "MetadataQuoter.hs"
      quotedPath = work </> "MetadataQuotedTarget.hs"
      marker = work </> "cancelled-history-marker"
      restoreA = copyFile (fixture "MetadataQuoteSupport.hs") helperPath
      helperFrontends diagnostics = length
        [line | line <- lines diagnostics
          , line == "tidepool-canonical-frontend module=MetadataQuoteSupport"
            || line == "tidepool-checked module=MetadataQuoteSupport target=False"]
      helperObjects prepared = do
        finalized <- maybe (fail "completed helper omitted its finalized Core owner") pure
          (Map.lookup helperName (pprFinalizedModules prepared))
        body <- case [body | body <- pprModules prepared
            , moduleName (pmModule body) == helperName] of
          [body] -> pure body
          _ -> fail "completed helper omitted its prepared original"
        (,) <$> (evaluate finalized >>= makeStableName) <*> (evaluate body >>= makeStableName)
      helperEvents stage diagnostics =
        [line | line <- lines diagnostics, "tidepool-reuse {" `isPrefixOf` line
          , ("\"stage\":\"" ++ stage ++ "\"") `isInfixOf` line
          , "\"unit\":\"main\"" `isInfixOf` line
          , "\"module\":\"MetadataQuoteSupport\"" `isInfixOf` line]
      requireHelperHit stage diagnostics = do
        let events = helperEvents stage diagnostics
        unless (any (isInfixOf "\"decision\":\"hit\"") events
            && not (any (isInfixOf "\"decision\":\"work\"") events)) $
          fail ("restored helper did not retain its " ++ stage ++ " owner: " ++ diagnostics)
  restoreA
  forM_ ["MetadataQuoter.hs","MetadataQuotedTarget.hs"] $ \name ->
    copyFile (fixture name) (work </> name)
  scopePath <- writeGenuineEmptyMetadataScope work
  let scope = emptySessionScope {ssRoot=work,ssExactScope=Just scopePath
        ,ssIncarnation=Just "cancelled-history"}
  withResidentPipelineSelectedRequests [work] $ \runRequest -> do
    originalObjects <- runRequest (pure ()) $ \compile -> do
      original <- compile (PreparedProducts Nothing) Set.empty GeneralCompile
        (Just scope) quoterPath [work] Nothing
      objects <- helperObjects original
      (quoted,quoteDiagnostics) <- captureDiagnostics $
        compile (PreparedProducts Nothing) Set.empty GeneralCompile
          (Just scope) quotedPath [work] Nothing
      unless (hasPreparedIntResultLiteral 42 quoted) $
        fail "completed A did not execute its real quoter with original42"
      quotedFinalized <- maybe (fail "executable promotion omitted completed helper Core") pure
        (Map.lookup helperName (pprFinalizedModules quoted))
      quotedIdentity <- evaluate quotedFinalized >>= makeStableName
      unless (quotedIdentity == fst objects && helperFrontends quoteDiagnostics == 0) $
        fail ("metadata-to-executable promotion replaced completed helper Core: " ++ quoteDiagnostics)
      mapM_ (`requireHelperHit` quoteDiagnostics) ["source_frontend","finalized_core"]
      pure objects
    (_,cancelDiagnostics) <- captureDiagnostics $ runRequest (pure ()) $ \compile -> do
      source <- readFile (fixture "CancelledMetadataQuoteSupport.hs")
      writeFile helperPath (T.unpack (T.replace "\"CANCELLED_HISTORY_MARKER\""
        (T.pack (show marker)) (T.pack source)))
      caller <- myThreadId
      let waitForSplice = do
            started <- doesFileExist marker
            unless started (threadDelay 10000 >> waitForSplice)
          cancelAtSplice = do
            started <- timeout 60000000 waitForSplice
            case started of
              Just () -> throwTo caller ThreadKilled
              Nothing -> throwTo caller (userError "cancelled history did not reach its real helper splice")
      interrupted <- bracket (forkIO cancelAtSplice) killThread $ \_ ->
        try (void (compile (PreparedProducts Nothing) Set.empty GeneralCompile
          (Just scope) quotedPath [work] Nothing)) :: IO (Either SomeException ())
      started <- doesFileExist marker
      unless (started && case interrupted of
          Left failure -> fromException failure == Just ThreadKilled
          Right () -> False) $
        fail "B was not interrupted inside its changed helper's real splice"
      requireFailedCompilerTransaction "cancelled history request" $
        compile CheckedEnvironment Set.empty GeneralCompile (Just scope) quoterPath [work] Nothing
    unless (any (\line -> "tidepool-reuse {" `isPrefixOf` line
        && "\"stage\":\"native_image\"" `isInfixOf` line
        && "\"decision\":\"epoch_rotated\"" `isInfixOf` line
        && "\"reason\":\"recovery\"" `isInfixOf` line) (lines cancelDiagnostics)) $
      fail "cancelled B did not confirm interpreter retirement at request close"
    restoreA
    runRequest (pure ()) $ \compile -> do
      (restored,diagnostics) <- captureDiagnostics $
        compile (PreparedProducts Nothing) Set.empty GeneralCompile (Just scope) quoterPath [work] Nothing
      restoredObjects <- helperObjects restored
      let sameFinalized = fst restoredObjects == fst originalObjects
          samePrepared = snd restoredObjects == snd originalObjects
      unless (sameFinalized && samePrepared && helperFrontends diagnostics == 0) $
        fail ("cancelled B discarded or rebound completed A's compiler objects: finalized="
          ++ show sameFinalized ++ " prepared=" ++ show samePrepared ++ "\n" ++ diagnostics)
      mapM_ (`requireHelperHit` diagnostics) ["source_frontend","finalized_core","prepared_body"]
      quoted <- compile (PreparedProducts Nothing) Set.empty GeneralCompile
        (Just scope) quotedPath [work] Nothing
      unless (hasPreparedIntResultLiteral 42 quoted) $
        fail "next A used cancelled B's result or a retired executable instead of original42"
  putStrLn "cancelled history: actual helper B interruption, poisoned request refusal, interpreter retirement, completed A identity/stage reuse and quoter42 passed"

-- Current candidate admission is dependency evidence for fresh importers;
-- yesterday's HPT entries cannot rescue a changed source or missing product.
exactTransactionCandidateReuse :: IO ()
exactTransactionCandidateReuse = withTiming $ withScratch $ \work -> do
  let fixture name = "test-source-boot/fixtures" </> name
      target = work </> "MemoReuseTarget.hs"
      anchorPath = work </> "OptionalAnchor.hs"
      dependencyPath = work </> "MemoReuseDependency.hs"
      dependencyOwner = mkModule (stringToUnit "main") (mkModuleName "MemoReuseDependency")
      frontends name diagnostics = length
        [line | line <- lines diagnostics
        , line == "tidepool-canonical-frontend module=" ++ name
          || line == "tidepool-checked module=" ++ name ++ " target=False"
          || ("tidepool-timing-detail parent=typecheck phase=" ++ name ++ " ") `isPrefixOf` line]
      isInt checked = maybe False (`eqType` intTy) (crResultType checked)
      dependencyObjects prepared = do
        finalized <- case Map.lookup (moduleName dependencyOwner) (pprFinalizedModules prepared) of
          Just value | mi_module (hm_iface (finalizedHomeModInfo value)) == dependencyOwner -> pure value
          _ -> fail "candidate importer lost its exact finalized main owner"
        body <- case [body | body <- pprModules prepared, pmModule body == dependencyOwner] of
          [body] | pmCoverage body == CompleteSourceModule -> pure body
          _ -> fail "candidate importer lost its complete prepared main owner"
        (,) <$> (evaluate finalized >>= makeStableName) <*> (evaluate body >>= makeStableName)
      dependencyEvents stage diagnostics =
        [line | line <- lines diagnostics, "tidepool-reuse {" `isPrefixOf` line
          , ("\"stage\":\"" ++ stage ++ "\"") `isInfixOf` line
          , "\"unit\":\"main\"" `isInfixOf` line
          , "\"module\":\"MemoReuseDependency\"" `isInfixOf` line]
      requireReuse label originalObjects prepared diagnostics = do
        objects <- dependencyObjects prepared
        unless (objects == originalObjects
            && frontends "MemoReuseDependency" diagnostics == 0
            && counterValues "transaction_reused_source_products" diagnostics == [1]) $
          fail (label ++ " lost completed importer A: same_objects="
            ++ show (objects == originalObjects) ++ "\n" ++ diagnostics)
        forM_ ["source_frontend", "finalized_core", "prepared_body"] $ \stage -> do
          let events = dependencyEvents stage diagnostics
          unless (any (isInfixOf "\"decision\":\"hit\"") events
              && not (any (isInfixOf "\"decision\":\"work\"") events)) $
            fail (label ++ " did not reuse its original " ++ stage ++ " owner: " ++ diagnostics)
  forM_ ["OptionalAnchor.hs", "MemoReuseDependency.hs", "MemoReuseTarget.hs"] $ \name ->
    copyFile (fixture name) (work </> name)
  original <- runPipelineSelected (PreparedProducts Nothing) target [work]
  originalFixture <- capturePreparedFixture work original
  writeGenuineCandidateManifestFor ["OptionalAnchor"] work originalFixture
  candidates <- readModuleCandidates (manifest work) >>= either fail pure
  candidate <- case candidates of
    [value] | candidateModule value == "OptionalAnchor" -> pure value
    _ -> fail "candidate memo control requires one genuine original leaf"
  scopePath <- writeGenuineEmptyMetadataScope work
  let scope = emptySessionScope {ssRoot=work,ssExactScope=Just scopePath
        ,ssIncarnation=Just "candidate-transaction-reuse"}
  withResidentPipelineSelectedRequests [work] $ \runRequest ->
    runRequest (pure ()) $ \compile -> do
      let check = compile (CheckedEnvironmentProducts (manifest work)) Set.empty GeneralCompile
            (Just scope) target [work] Nothing
          native = compile (PreparedProducts (Just (manifest work))) Set.empty GeneralCompile
            (Just scope) target [work] Nothing
          requireAccepted prepared diagnostics = unless
            (map candidateOriginalIdentity (pprAcceptedCandidates prepared) == [candidateOriginalIdentity candidate]
              && frontends "OptionalAnchor" diagnostics == 0
              && fmap renderType (prResultType (pprPipelineResult prepared)) == Just "Int") $
                fail ("candidate memo control lost current exact native admission or result type: " ++ diagnostics)
      -- Seed a genuinely finalized importer. Deferred metadata-only checking
      -- does not itself promise a canonical product to promote in this test.
      (cold,coldDiagnostics) <- captureDiagnostics native
      requireAccepted cold coldDiagnostics
      unless (frontends "MemoReuseDependency" coldDiagnostics == 1
          && Map.member (mkModuleName "MemoReuseDependency") (pprFinalizedModules cold)) $
        fail "cold candidate native compile did not finalize its fresh importer"
      originalObjects <- dependencyObjects cold
      (checked,checkedDiagnostics) <- captureDiagnostics check
      unless (isInt checked && frontends "MemoReuseDependency" checkedDiagnostics == 0
          && counterValues "transaction_reused_source_products" checkedDiagnostics == [1]) $
        fail "checking replayed its already finalized candidate importer"
      (warm,warmDiagnostics) <- captureDiagnostics native
      requireAccepted warm warmDiagnostics
      requireReuse "warm candidate native" originalObjects warm warmDiagnostics
      (do
        writeFile anchorPath "module OptionalAnchor where\nanchor :: Bool\nanchor = True\n"
        forM_ ["changed candidate B", "repeated refused candidate B"] $ \label -> do
          (changed,diagnostics) <- captureDiagnostics (sourceFailureDiagnostics check)
          case changed of
            Left failures | any (\diagnostic -> sourceDiagnosticAt (mkModuleName "MemoReuseDependency") "Bool" diagnostic
                && "Int" `isInfixOf` dMessage diagnostic) failures -> pure ()
            Left failures -> fail (label ++ " failed for another reason: " ++ show failures)
            Right _ -> fail (label ++ " borrowed the old candidate or importer")
          unless (frontends "OptionalAnchor" diagnostics == 1
              && any (isInfixOf "\"decision\":\"miss\"")
                (dependencyEvents "source_frontend" diagnostics)
              && not (any (isInfixOf "\"decision\":\"hit\"")
                (dependencyEvents "source_frontend" diagnostics))
              && not (any (\line -> "tidepool-reuse {" `isPrefixOf` line
                && "\"stage\":\"interface\"" `isInfixOf` line
                && "\"decision\":\"complete\"" `isInfixOf` line) (lines diagnostics))) $
            fail (label ++ " reused partial work or fabricated a completed interface cycle: " ++ diagnostics)
        ) `finally` copyFile (fixture "OptionalAnchor.hs") anchorPath
      (recovered,recoveryDiagnostics) <- captureDiagnostics native
      requireAccepted recovered recoveryDiagnostics
      requireReuse "restored A after refused B" originalObjects recovered recoveryDiagnostics
      let productPath = candidateProductPath candidate
      productBytes <- BS.readFile productPath
      BS.writeFile productPath (BSC.pack "invalid original native product")
      (refused,refusalDiagnostics) <- captureDiagnostics native
        `finally` BS.writeFile productPath productBytes
      unless (null (pprAcceptedCandidates refused)
          && frontends "OptionalAnchor" refusalDiagnostics == 1
          && frontends "MemoReuseDependency" refusalDiagnostics == 1
          && counterValues "transaction_reused_source_products" refusalDiagnostics == [0]) $
        fail ("previous candidate authority or importer bypassed current native-product refusal: "
          ++ refusalDiagnostics)
      (restored,restoredDiagnostics) <- captureDiagnostics native
      requireAccepted restored restoredDiagnostics
      unless (frontends "MemoReuseDependency" restoredDiagnostics == 0
          && counterValues "transaction_reused_source_products" restoredDiagnostics == [1]) $
        fail ("restored current candidate did not recover its independently validated importer: "
          ++ restoredDiagnostics)
  putStrLn "exact candidate memo: current admission, exact completed importer A identity, repeated B refusal without partial publication, native-product refusal and recovery passed"

exactLegacyValueIsolation :: IO ()
exactLegacyValueIsolation = withTiming $ withScratch $ \work -> do
  valueOwner <- maybe (fail "invalid legacy isolation value owner") pure
    (parseValModule "Tidepool.Session.Val.G2")
  let fixture name = "test-source-boot/fixtures" </> name
      alternate = work </> "alternate-values"
      consumer = work </> "CheckedValueConsumer.hs"
      target = work </> "LegacyValueNativeTarget.hs"
      produce root valueFixture consumerFixture = do
        let source = root </> "Tidepool/Session/Val/G2.hs"
        createDirectoryIfMissing True (takeDirectory source)
        copyFile (fixture valueFixture) source
        copyFile (fixture consumerFixture) (root </> "CheckedValueConsumer.hs")
        produced <- runPipelineSelected (PreparedProducts Nothing)
          (root </> "CheckedValueConsumer.hs") [root]
        iface <- maybe (fail "legacy value producer omitted its real interface") pure
          (Map.lookup (mkModuleName "Tidepool.Session.Val.G2") (pprProductInterfaces produced))
        writeBinIface (targetProfile (hsc_dflags (prHscEnv (pprPipelineResult produced))))
          QuietBinIFace NormalCompression (sessionHiPath root valueOwner) iface
        renameFile source (replaceExtension source "retained-source")
        BS.readFile (sessionHiPath root valueOwner)
  intBytes <- produce work "CheckedValueG2.hs" "CheckedValueConsumer.hs"
  boolBytes <- produce alternate "CheckedValueG2Bool.hs" "CheckedValueBoolConsumer.hs"
  copyFile (fixture "LegacyValueNativeTarget.hs") target
  scopePath <- writeGenuineEmptyMetadataScope work
  let scope = emptySessionScope {ssRoot=work,ssExactScope=Just scopePath
        ,ssValIfaces=[valueOwner],ssIncarnation=Just "legacy-exact-isolation"}
  base <- readExactScope scopePath >>= either fail pure
  let value = ExactIfaceArtifact "main" "Tidepool.Session.Val.G2"
        (sessionHiPath work valueOwner) (digest intBytes) []
  admitted <- admitInspectionScope base [work] [value]
  withResidentPipelineSelected [work] $ \compile -> do
    let native session = compile (PreparedProducts Nothing) Set.empty GeneralCompile
          (Just session) target [work] Nothing
        requireNativeValue label result = do
          let owner = mkModule (stringToUnit "main") (mkModuleName "CheckedValueConsumer")
              entry = tcg_mod (prTargetTcGblEnv (pprPipelineResult result))
          (answer,body) <- uniqueBinding label owner "__result" result
          (_,root) <- uniqueBinding label entry "__result" result
          unless (boxedInt 42 body && case root of
              Core.Var binder -> idName binder == idName answer
              _ -> boxedInt 42 root) $
            fail (label ++ ": expected the checked dependency's 42 at the entry, got "
              ++ take 1024 (showSDocUnsafe (ppr (root,body))))
        seed = do
          (result,diagnostics) <- captureDiagnostics (native scope)
          requireNativeValue "legacy isolation" result
          unless (counterValues "transaction_reused_source_products" diagnostics == [0]) $
            fail "legacy isolation reused an unauthenticated dependency"
          let completed = pprPipelineResult result
              environment = prHscEnv completed
          captured <- case prInjectedSessionInterfaces completed of
            [capture] -> pure capture
            _ -> fail "legacy value did not retain exactly its actual injected allocation"
          let (_,captureHome) = capturedSessionCompilerProduct captured
          unless (mi_iface_hash (mi_final_exts (hm_iface captureHome)) /= fingerprint0) $
            fail "legacy ordinary value control did not produce its nonzero interface hash"
          closure <- captureCompletedInterfaceInputs environment emptyHydratedInterfaceClosure [(value,captured)] []
          retained <- retainInstalledInterfaceInputs environment closure
          let key = (exactUnit value,exactModule value)
              absent = hscUpdateHPT (filterHpt ((/= mi_module (hm_iface captureHome)) . mi_module . hm_iface)) environment
              requireFailure label expected action = do
                outcome <- try (void action) :: IO (Either InterfaceInputFailure ())
                unless (outcome == Left expected) (fail (label ++ ": " ++ show outcome))
              requireInt label selected = do
                (_,selectedHome) <- either fail pure (hydratedInterfaceProduct selected value)
                unless ([renderType (idType identifier) | identifier <- typeEnvIds (md_types (hm_details selectedHome))
                    , getOccString identifier == "x"] == ["Int"]) $
                  fail (label ++ " changed the retained nonzero legacy value's actual type")
          requireInt "strict retention" retained
          -- Deliberate raw-HPT corruption is a boundary control, not a claim
          -- that a production transition publishes this substituted details knot.
          unrelated <- maybe (fail "details control lost its genuine consumer home") pure
            (lookupHpt (hsc_HPT environment) (mkModuleName "CheckedValueConsumer"))
          let substituted = captureHome {hm_details=hm_details unrelated}
              substitutedEnvironment = hscUpdateHPT
                (\table -> addToHpt table (renderSessionModule valueOwner) substituted) environment
          unless (null [identifier | identifier <- typeEnvIds (md_types (hm_details substituted))
              , getOccString identifier == "x"]) $
            fail "details corruption control retained the captured value's semantic table"
          requireFailure "retention accepted deliberately substituted Session details"
            (InterfacePhaseHomeConflict key (PhaseHomeSessionAllocationChanged RetainInstalledHomes DetailsOnly))
            (retainInstalledInterfaceInputs substitutedEnvironment closure)
          requireFailure "retention installed a missing capture" (InterfaceHydratedHomeMissing key)
            (retainInstalledInterfaceInputs absent closure)
          completedInputs <- either throwIO pure (hydratedClosureAsCapturedInputs closure)
          installed <- hydrateInterfaceInputs absent completedInputs
          requireInt "generic completed acquisition" installed
          (replacement,_) <- injectSessionScopeWithCaptures scope absent
          replacementHome <- maybe (fail "reinjection control lost its actual home") pure
            (lookupHpt (hsc_HPT replacement) (renderSessionModule valueOwner))
          unless (mi_iface_hash (mi_final_exts (hm_iface replacementHome))
              == mi_iface_hash (mi_final_exts (hm_iface captureHome))) $
            fail "reinjection control changed bytes instead of the compiler allocation"
          requireFailure "retention accepted another same-hash capture allocation"
            (InterfacePhaseHomeConflict key (PhaseHomeSessionAllocationChanged RetainInstalledHomes InterfaceAndDetails))
            (retainInstalledInterfaceInputs replacement closure)
          requireFailure "generic acquisition replaced another captured allocation"
            (InterfacePhaseHomeConflict key (PhaseHomeInterfaceAllocationChanged SelectPreKnotHome))
            (hydrateInterfaceInputs replacement completedInputs)
        refuse session = sourceFailureDiagnostics (native session) >>= \case
          Left diagnostics | any (\diagnostic -> sourceDiagnosticAt (mkModuleName "CheckedValueConsumer") "Bool" diagnostic
              && "Int" `isInfixOf` dMessage diagnostic) diagnostics -> pure ()
          Left diagnostics -> fail ("changed legacy value failed for another reason: " ++ show diagnostics)
          Right _ -> fail "exact reuse borrowed old Int dependency Core after legacy Bool injection"
    seed
    BS.writeFile (sessionHiPath work valueOwner) boolBytes
    refuse scope
    BS.writeFile (sessionHiPath work valueOwner) intBytes
    seed
    refuse scope {ssRoot=alternate}
    seed
    _ <- compile (PreparedProducts Nothing) Set.empty (ExactScopeCompile GeneralCompile admitted)
      (Just scope {ssExactScope=Just (scopeManifestPath admitted)}) target [work] Nothing
    (authenticated,authenticatedDiagnostics) <- captureDiagnostics $
      compile (PreparedProducts Nothing) Set.empty (ExactScopeCompile GeneralCompile admitted)
        (Just scope {ssRoot=alternate,ssExactScope=Just (scopeManifestPath admitted)}) target [work] Nothing
    requireNativeValue "authenticated reuse" authenticated
    unless (counterValues "transaction_reused_source_products" authenticatedDiagnostics == [1]) $
      fail "authenticated checked values lost reuse or consumed the unsealed replacement root"
  putStrLn "exact legacy value isolation: native dependency seeds, same-root interface drift, root substitution and recovery passed"

exactLoadedMetadata :: IO ()
exactLoadedMetadata = withTiming $ withScratch $ \work -> do
  let fixture name = "test-source-boot/fixtures" </> name
      install name = copyFile (fixture name) (work </> name)
      resultType = fmap renderType . crResultType
      loadedOwner = "tidepool-checked-loaded-source module=MetadataOwner"
      checkedOwner = "tidepool-checked module=MetadataOwner target=False"
      reusedOwner = "tidepool-checked-reused-source module=MetadataOwner"
      frontendCount name diagnostics = length (filter (==
          "tidepool-canonical-frontend module=" ++ name) (lines diagnostics))
        + length (filter (== "tidepool-checked module=" ++ name ++ " target=False") (lines diagnostics))
      moduleInterface name env = do
        let owner = mkModule (stringToUnit "main") (mkModuleName name)
        case lookupHpt (hsc_HPT env) (moduleName owner) of
          Just home | mi_module (hm_iface home) == owner ->
            serializeOriginalInterface env work (hm_iface home)
          _ -> fail ("loaded metadata lost the original main:" ++ name ++ " interface")
      ownerInterface = moduleInterface "MetadataOwner" . crHscEnv
  forM_ ["MetadataOwner.hs", "MetadataTarget.hs", "MetadataExtensionOnlyTarget.hs", "MetadataLoadedFamily.hs"
    , "MetadataFamilyTarget.hs", "MetadataHiddenFamily.hs", "MetadataUntracked.hs"
    , "MetadataUntrackedTarget.hs", "MetadataQuoter.hs", "MetadataQuotedTarget.hs", "MetadataQuoteSupport.hs"] install
  scopePath <- writeGenuineEmptyMetadataScope work
  let scope = emptySessionScope { ssRoot = work, ssExactScope = Just scopePath
        , ssIncarnation = Just "loaded-metadata-test" }
  withResidentPipelineSelected [work] $ \compile -> do
    let checked name = compile CheckedEnvironment Set.empty GeneralCompile (Just scope)
          (work </> name) [work] Nothing
    (ordinary, ordinaryDiagnostics) <- captureDiagnostics $
      compile CheckedEnvironment Set.empty GeneralCompile Nothing
        (work </> "MetadataTarget.hs") [work] Nothing
    unless (resultType ordinary == Just "Int"
        && frontendCount "MetadataOwner" ordinaryDiagnostics == 1
        && loadedOwner `elem` lines ordinaryDiagnostics
        && checkedOwner `notElem` lines ordinaryDiagnostics
        && counterValues "transaction_reused_source_products" ordinaryDiagnostics == [0]
        && "tidepool-checked module=MetadataTarget target=True" `elem` lines ordinaryDiagnostics) $ do
      hPutStrLn stderr ("loaded metadata captured original-cycle diagnostics:\n" ++ ordinaryDiagnostics)
      fail "cold metadata did not compile its source owner once and check the target"
    originalInterface <- ownerInterface ordinary
    (exact, diagnostics) <- captureDiagnostics (checked "MetadataTarget.hs")
    selectedInterface <- ownerInterface exact
    let ownerFrontends = frontendCount "MetadataOwner" diagnostics
        loadedOwnerSeen = loadedOwner `elem` lines diagnostics
        checkedOwnerSeen = checkedOwner `elem` lines diagnostics
        targetCheckedSeen = "tidepool-checked module=MetadataTarget target=True" `elem` lines diagnostics
        observations =
          [ ("exact_type_int", resultType exact == Just "Int")
          , ("ordinary_exact_type_equal", resultType ordinary == resultType exact)
          , ("owner_frontends_reused", ownerFrontends == 0)
          , ("owner_reused_original_interface", originalInterface == selectedInterface)
          , ("owner_reused_source_once", reusedOwner `elem` lines diagnostics
              && counterValues "transaction_reused_source_products" diagnostics == [1])
          , ("owner_not_recompiled", not loadedOwnerSeen && not checkedOwnerSeen)
          , ("target_checked", targetCheckedSeen)
          ]
    unless (all snd observations) $ do
      hPutStrLn stderr ("exact loaded metadata captured second-cycle diagnostics:\n" ++ diagnostics)
      fail ("exact metadata lost its completed source owner or changed its instance result: observations="
        ++ show observations ++ " ordinary_type=" ++ show (resultType ordinary)
        ++ " exact_type=" ++ show (resultType exact) ++ " owner_frontends=" ++ show ownerFrontends
        ++ " owner_loaded=" ++ show loadedOwnerSeen ++ " owner_checked=" ++ show checkedOwnerSeen)
    putStrLn ("exact loaded metadata evidence: cold_owner_frontends="
      ++ show (frontendCount "MetadataOwner" ordinaryDiagnostics)
      ++ " warm_owner_frontends=" ++ show ownerFrontends
      ++ " same_original_interface=" ++ show (originalInterface == selectedInterface))
    (extensionOnly, extensionDiagnostics) <- captureDiagnostics
      (checked "MetadataExtensionOnlyTarget.hs")
    let executableOwner env = case lookupHpt (hsc_HPT env) (mkModuleName "MetadataOwner") of
          Just hmi -> let linkable = hm_linkable hmi
            in isJust (homeMod_bytecode linkable) || isJust (homeMod_object linkable)
          Nothing -> False
    unless (resultType extensionOnly == resultType exact
        && counterValues "quasiquote_codegen_elided_modules" extensionDiagnostics == [1]
        && not (executableOwner (crHscEnv extensionOnly))) $
      fail "extension-only metadata unnecessarily provisioned an executable dependency"
    (extensionNative, nativeDiagnostics) <- captureDiagnostics $
      compile (PreparedProducts Nothing) Set.empty GeneralCompile (Just scope)
        (work </> "MetadataExtensionOnlyTarget.hs") [work] Nothing
    unless (hasPreparedIntResultLiteral 42 extensionNative
        && counterValues "quasiquote_codegen_elided_modules" nativeDiagnostics == [1]
        && not (executableOwner (prHscEnv (pprPipelineResult extensionNative)))) $
      fail "extension-only native compilation changed its result or retained dependency execution"
    copyFile (fixture "MetadataOwnerWithoutInstance.hs") (work </> "MetadataOwner.hs")
    changed <- sourceFailureDiagnostics (checked "MetadataTarget.hs")
    case changed of
      Left diagnostics | any (\diagnostic -> sourceDiagnosticAt (mkModuleName "MetadataTarget")
          "No instance for" diagnostic && "Available Int" `isInfixOf` dMessage diagnostic) diagnostics -> pure ()
      Left diagnostics -> fail ("instance removal had another source failure: " ++ show diagnostics)
      Right _ -> fail "fresh exact scope reused the previous source instance"
    install "MetadataOwner.hs"
    recovered <- checked "MetadataTarget.hs"
    unless (resultType recovered == Just "Int") $ fail "exact metadata did not recover after source refusal"
    (quoted, quoteDiagnostics) <- captureDiagnostics (checked "MetadataQuotedTarget.hs")
    unless (resultType quoted == Just "Int"
        && null (counterValues "quasiquote_codegen_elided_modules" quoteDiagnostics)
        && "tidepool-checked-dependency-executable module=MetadataQuoter bytecode=True object=False" `elem` lines quoteDiagnostics
        && frontendCount "MetadataQuoter" quoteDiagnostics == 1) $
      fail "exact metadata discarded the loaded quoter's executable linkable"
    originalQuoterInterface <- moduleInterface "MetadataQuoter" (crHscEnv quoted)
    quoterProducer <- compile (PreparedProducts Nothing) Set.empty GeneralCompile Nothing
      (work </> "MetadataQuoter.hs") [work] Nothing
    -- The helper has no TH extension or quotation itself. GHC's graph still
    -- requires its bytecode when the quoter executes in the target.
    quoterFixture <- capturePreparedFixture work quoterProducer
    writeGenuineCandidateManifestFor ["MetadataQuoteSupport"] work quoterFixture
    offered <- readModuleCandidates (manifest work) >>= either fail pure
    originalHelper <- case offered of
      [candidate] | candidateUnit candidate == "main"
        && candidateModule candidate == "MetadataQuoteSupport" -> pure candidate
      _ -> fail "native quoter fixture did not issue its unique original helper"
    originalHelperInterface <- BS.readFile (candidateInterface originalHelper)
    (quotedCandidate, candidateQuoteDiagnostics) <- captureDiagnostics $
      compile (CheckedEnvironmentProducts (manifest work)) Set.empty GeneralCompile (Just scope)
        (work </> "MetadataQuotedTarget.hs") [work] Nothing
    selectedQuoterInterface <- moduleInterface "MetadataQuoter" (crHscEnv quotedCandidate)
    selectedHelperInterface <- moduleInterface "MetadataQuoteSupport" (crHscEnv quotedCandidate)
    let candidateObservations =
          [ ("result_int", resultType quotedCandidate == Just "Int")
          , ("quoter_frontend_reused", frontendCount "MetadataQuoter" candidateQuoteDiagnostics == 0)
          , ("quoter_reused_source_once", "tidepool-checked-reused-source module=MetadataQuoter" `elem` lines candidateQuoteDiagnostics
              && counterValues "transaction_reused_source_products" candidateQuoteDiagnostics == [1])
          , ("same_original_quoter_interface", selectedQuoterInterface == originalQuoterInterface)
          , ("same_original_helper_interface", selectedHelperInterface == originalHelperInterface)
          , ("helper_frontend_not_replayed", frontendCount "MetadataQuoteSupport" candidateQuoteDiagnostics == 0)
          , ("helper_bytecode_available", "tidepool-checked-dependency-executable module=MetadataQuoteSupport bytecode=True object=False" `elem` lines candidateQuoteDiagnostics)
          , ("helper_executable_demand", counterValues "candidate_executable_required" candidateQuoteDiagnostics == [1])
          , ("original_helper_accepted", counterValues "candidate_admission.CandidateAccepted" candidateQuoteDiagnostics == [1])
          , ("target_checked", "tidepool-checked module=MetadataQuotedTarget target=True" `elem` lines candidateQuoteDiagnostics)
          ]
    unless (all snd candidateObservations) $ do
      hPutStrLn stderr ("candidate quoter observations=" ++ show candidateObservations
        ++ "\n" ++ candidateQuoteDiagnostics)
      fail "source candidate lost its original quoter or required helper executable"
    putStrLn ("candidate loaded metadata evidence: accepted_count="
      ++ show (counterValues "candidate_admission.CandidateAccepted" candidateQuoteDiagnostics)
      ++ " executable_demand=" ++ show (counterValues "candidate_executable_required" candidateQuoteDiagnostics)
      ++ " helper_frontends=" ++ show (frontendCount "MetadataQuoteSupport" candidateQuoteDiagnostics)
      ++ " quoter_frontends=" ++ show (frontendCount "MetadataQuoter" candidateQuoteDiagnostics))
    let observedTarget = work </> "MetadataObservedQuotedTarget.hs"
        quoterCounter = work </> "metadata-quoter-executions"
        requireExecutions expected diagnostics = do
          actual <- lines <$> readFile quoterCounter
          unless (actual == replicate expected "42") $ do
            hPutStrLn stderr ("native quoter executions=" ++ show actual ++ "\n" ++ diagnostics)
            fail "candidate quoter did not execute its original native helper exactly once per target"
    observedSource <- T.pack <$> readFile (fixture "MetadataObservedQuotedTarget.hs")
    writeFile observedTarget (T.unpack (T.replace "{{QUOTER_COUNTER}}" (T.pack quoterCounter) observedSource))
    (observed, observedDiagnostics) <- captureDiagnostics $
      compile (CheckedEnvironmentProducts (manifest work)) Set.empty GeneralCompile (Just scope)
        observedTarget [work] Nothing
    requireExecutions 1 observedDiagnostics
    unless (resultType observed == Just "Int"
        && frontendCount "MetadataQuoteSupport" observedDiagnostics == 0
        && frontendCount "MetadataQuoter" observedDiagnostics == 0
        && counterValues "candidate_executable_required" observedDiagnostics == [1]) $ do
      hPutStrLn stderr observedDiagnostics
      fail "native quoter observation replayed a provider frontend or lost executable demand"
    (observedNative, observedNativeDiagnostics) <- captureDiagnostics $
      compile (PreparedProducts (Just (manifest work))) Set.empty GeneralCompile (Just scope)
        observedTarget [work] Nothing
    requireExecutions 2 observedNativeDiagnostics
    unless (hasPreparedIntResultLiteral 42 observedNative
        && map candidateOriginalIdentity (pprAcceptedCandidates observedNative)
          == [candidateOriginalIdentity originalHelper]
        && frontendCount "MetadataQuoteSupport" observedNativeDiagnostics == 0
        && frontendCount "MetadataQuoter" observedNativeDiagnostics == 0) $ do
      hPutStrLn stderr observedNativeDiagnostics
      fail "candidate quoter lost native result42 or its complete original helper"
    hidden <- compile (PreparedProducts Nothing) Set.empty GeneralCompile Nothing
      (work </> "MetadataHiddenFamily.hs") [work] Nothing
    hiddenFixture <- capturePreparedFixture work hidden
    hiddenScopePath <- writeGenuineMetadataScope work ["MetadataHiddenFamily"] hiddenFixture
    let hiddenScope = scope {ssExactScope=Just hiddenScopePath}
    ordinaryProducts <- compile (PreparedProducts Nothing) Set.empty GeneralCompile Nothing
      (work </> "MetadataTarget.hs") [work] Nothing
    ordinaryFixture <- capturePreparedFixture work ordinaryProducts
    writeGenuineCandidateManifestFor ["MetadataOwner"] work ordinaryFixture
    disjoint <- compile (PreparedProducts (Just (manifest work))) Set.empty GeneralCompile (Just hiddenScope)
      (work </> "MetadataTarget.hs") [work] Nothing
    unless (map candidateModule (pprAcceptedCandidates disjoint) == ["MetadataOwner"]
        && fmap renderType (prResultType (pprPipelineResult disjoint)) == Just "Int"
        && "MetadataHiddenFamily" `notElem`
          [moduleNameString (ms_mod_name summary)
          | ModuleNode _ summary <- mgModSummaries' (hsc_mod_graph (prHscEnv (pprPipelineResult disjoint)))]) $
      fail "disjoint source candidate lost exact hidden-owner graph isolation"
    -- Metadata-only admission consumes the certified interface without asking
    -- for its companion Core. Exercise the real final checked receipt path.
    delivered <- readModuleCandidates (manifest work) >>= either fail pure
    owner <- case [candidate | candidate <- delivered, candidateModule candidate == "MetadataOwner"] of
      [candidate] -> pure candidate
      _ -> fail "genuine metadata fixture lost its native owner"
    let corePath = fst (candidateCoreDescriptor (candidateModuleInterface owner))
    originalCore <- BS.readFile corePath
    (do
      removeFile corePath
      (metadataOnly, metadataDiagnostics) <- captureDiagnostics $
        compile (CheckedEnvironmentProducts (manifest work)) Set.empty GeneralCompile (Just hiddenScope)
          (work </> "MetadataTarget.hs") [work] Nothing
      restoredCore <- doesFileExist corePath
      unless (resultType metadataOnly == Just "Int" && not restoredCore
          && counterValues "candidate_admission.CandidateAccepted" metadataDiagnostics == [1]
          && counterValues "candidate_executable_required" metadataDiagnostics == [0]
          && counterValues "candidate_compiler_view_attempt" metadataDiagnostics == [0]
          && counterValues "candidate_compiler_view_complete" metadataDiagnostics == [0]) $
        fail "metadata-only candidate required or restored executable Core"
      putStrLn ("metadata-only candidate evidence: accepted_count="
        ++ show (counterValues "candidate_admission.CandidateAccepted" metadataDiagnostics)
        ++ " executable_demand=" ++ show (counterValues "candidate_executable_required" metadataDiagnostics)
        ++ " owner_frontends=" ++ show (frontendCount "MetadataOwner" metadataDiagnostics))
      ) `finally` BS.writeFile corePath originalCore
    copyFile (fixture "MetadataLoadedFamilyCompatible.hs") (work </> "MetadataLoadedFamily.hs")
    compatibleFamily <- compile CheckedEnvironment Set.empty GeneralCompile (Just hiddenScope)
      (work </> "MetadataFamilyTarget.hs") [work] Nothing
    unless (resultType compatibleFamily == Just "Int") $
      fail "compatible loaded and hidden exact family equations did not establish warm state"
    install "MetadataLoadedFamily.hs"
    let requireConflict check label = do
          family <- try (check CheckedEnvironment Set.empty GeneralCompile (Just hiddenScope)
            (work </> "MetadataFamilyTarget.hs") [work] Nothing)
          case family of
            Left (FamilyConsistencyRejection FamilyInstanceConflict _) -> pure ()
            Left failure -> throwIO failure
            Right _ -> fail ("loaded metadata accepted hidden " ++ label ++ " family conflict")
    requireConflict compile "original"
    -- The alternative orphan is valid on its own, even with Data.Text
    -- resident. Adding the hidden original restores the package obligation
    -- without importing that original or exposing its orphans to lookup.
    writeFile (work </> "MetadataLoadedFamily.hs") (unlines
      [ "{-# LANGUAGE TypeFamilies #-}"
      , "module MetadataLoadedFamily where"
      , "import GHC.Exts (IsList(..))"
      , "import Data.Text.Internal (Text)"
      , "instance IsList Text where"
      , "  type Item Text = Bool"
      , "  fromList _ = undefined"
      , "  toList _ = []" ])
    void (compile CheckedEnvironment Set.empty GeneralCompile Nothing
      (work </> "MetadataFamilyTarget.hs") [work] Nothing)
    requireConflict compile "package"
    withResidentPipelineSelected [work] $ \cold -> requireConflict cold "cold package"
    copyFile (fixture "MetadataLoadedFamilyCompatible.hs") (work </> "MetadataLoadedFamily.hs")
    recoveredFamily <- compile CheckedEnvironment Set.empty GeneralCompile (Just hiddenScope)
      (work </> "MetadataFamilyTarget.hs") [work] Nothing
    unless (resultType recoveredFamily == Just "Int") $
      fail "family conflict retained stale source equations in the next exact preflight"
    (_, untrackedDiagnostics) <- captureDiagnostics (checked "MetadataUntrackedTarget.hs")
    unless (frontendCount "MetadataUntracked" untrackedDiagnostics == 1
        && "tidepool-checked-loaded-source module=MetadataUntracked" `elem` lines untrackedDiagnostics) $
      fail "untracked compile-time input repeated its native frontend"
    receipts <- listDirectory (work </> ".exact-compilations")
    receiptSafety <- fmap catMaybes $ forM receipts $ \entry -> do
      exactCompilationCacheSafety (work </> "MetadataUntrackedTarget.hs")
        (work </> ".exact-compilations" </> entry </> "receipt.cbor")
    case receiptSafety of
      [cacheSafe] -> do
        putStrLn ("untracked target receipt cache_safe=" ++ show cacheSafe)
        unless (not cacheSafe) $
          fail "untracked dependency receipt marked dependency evidence cache_safe=true"
      [] -> fail "no exact compilation receipt matched the untracked target source"
      _ -> fail ("multiple exact compilation receipts matched the untracked target: "
        ++ show (length receiptSafety))
  putStrLn "exact loaded metadata: parity, extension-only execution elision, source drift, quoter bytecode, hidden family and untracked input passed"

-- A downstream module uses two markers, an ordinary function and nullary
-- constructors. The frozen Original census and executable projection must
-- agree when the defining owner is reused without executable marker bodies.
preparedMarkerDependencies :: IO ()
preparedMarkerDependencies = withScratch $ \work -> do
  createDirectoryIfMissing True (work </> "Tidepool/Internal")
  copyFile "lib/Tidepool/Internal/RequestSite.hs" (work </> "Tidepool/Internal/RequestSite.hs")
  copyFile "test-source-boot/fixtures/MarkerCensusActor.hs" (work </> "Tidepool/Actor.hs")
  let target = work </> "MarkerCensusExpr.hs"
      names = ["Tidepool.Internal.RequestSite", "Tidepool.Actor"]
      identity occurrence = SymbolIdentity "main" "Tidepool.Actor" "value" occurrence Nothing
      expected = Set.fromList (map identity ["serveSited", "receiveSited", "ordinary"])
      markers = Set.fromList (map identity ["serve", "receive"])
      inspect prepared = do
        target' <- case [value | value <- pprModules prepared
            , moduleNameString (moduleName (pmModule value)) == "MarkerCensusExpr"] of
          [value] -> pure value
          _ -> fail "marker census fixture lost downstream module"
        unless (null (pmSiteRejections target') && length (pmYieldSites target') == 2) $
          fail "downstream marker applications did not elaborate"
        let context = ProjectionContext "test" "matched"
              (TargetDescriptor X86_64 LittleEndian 64 64 "sysv64" []) Map.empty Map.empty
              (SymbolIdentity "main" "MarkerCensusExpr" "value" "__result" Nothing)
              [] Nothing Nothing Nothing Nothing
        program <- either (fail . show) pure (projectPrepared context [target'])
        let globals = Set.fromList (map globalIdentity (programGlobals program))
        unless (expected `Set.isSubsetOf` globals && Set.null (Set.intersection markers globals)
            && all ((/= "Nothing") . symbolOccurrence) (Set.toList globals)) $
          fail "prepared executable changed ordinary/nullary dependencies or retained markers"
  copyFile "test-source-boot/fixtures/MarkerCensusExpr.hs" target
  cold <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty CertifyHomeProductsCompile
    Nothing target [work] Nothing
  inspect cold
  captured <- capturePreparedFixture work cold
  writeGenuineCandidateManifestFor names work captured
  warm <- runPipelineSessionSelected (PreparedProducts (Just (manifest work))) Set.empty GeneralCompile
    Nothing target [work] Nothing
  inspect warm
  unless (all (`notElem` preparedNames warm) names) $
    fail "marker regression did not reuse original defining owners"
  let available = Set.fromList (Map.elems (pprOriginalBindings warm))
  unless (expected `Set.isSubsetOf` available && Set.null (Set.intersection markers available)) $
    fail "frozen Original symbol census disagrees with executable sibling demand"
  let env = prHscEnv (pprPipelineResult cold)
  home <- maybe (fail "marker fixture lost its defining HMI") pure
    (lookupHpt (hsc_HPT env) (mkModuleName "Tidepool.Actor"))
  let identifiers = [binder | binder <- typeEnvIds (md_types (hm_details home))
        , getOccString binder `elem` ["serve", "receive", "ordinary"]]
  projected <- preparedExecutableDependencies env [] identifiers
  unless (expected `Set.isSubsetOf` Set.fromList (map preparedRootIdentity projected)) $
    fail "early dependency census did not resolve actual executable Ids"

-- Native candidates and exact owners bypass fresh preparation. Their defining
-- interfaces must still supply typed site siblings without widening imports.
hydratedSiteSiblings :: IO ()
hydratedSiteSiblings = withScratch $ \work -> do
  let requestName = "Tidepool.Actors.Internal.Agent"
      replyName = "Tidepool.Agent.Reply.Internal"
      names = ["Tidepool.Internal.RequestSite",replyName,requestName]
      target = work </> "HydratedSiteExpr.hs"
      requestPath = work </> "Tidepool/Actors/Internal/Agent.hs"
      replyPath = work </> "Tidepool/Agent/Reply/Internal.hs"
      compile selection session = runPipelineSessionSelected selection Set.empty GeneralCompile
        session target [work] Nothing
      targetModule prepared = case [value | value <- pprModules prepared
          , moduleNameString (moduleName (pmModule value)) == "HydratedSiteExpr"] of
        [value] -> pure value
        _ -> fail "hydrated sibling fixture lost its target"
      evidence prepared = do
        target' <- targetModule prepared
        unless (null (pmSiteRejections target')) $
          fail ("hydrated request site was rejected: " ++ show (map srMessage (pmSiteRejections target')))
        let root = SymbolIdentity "main" "HydratedSiteExpr" "value" "__result" Nothing
            sibling = SymbolIdentity "main" "Tidepool.Actors.Internal.Agent" "value" "requestSited" Nothing
            context = ProjectionContext "test" "matched"
              (TargetDescriptor X86_64 LittleEndian 64 64 "sysv64" []) Map.empty Map.empty
              root [] Nothing Nothing Nothing Nothing
            tops (NonRecursive binding) = [binding]
            tops (Recursive bindings) = bindings
        program <- either (fail . show) pure (projectPrepared context [target'])
        unless (any (\(TopBinding identity _) -> identity == root)
              (concatMap tops (programBindings program))
            && any ((== sibling) . globalIdentity) (programGlobals program)) $
          fail "hydrated sibling lost its capture root or original defining global"
        unless (all (\global -> let identity = globalIdentity global in
            symbolModule identity /= "Tidepool.Internal.RequestSite"
              || symbolOccurrence identity /= "RequestSite") (programGlobals program)) $
          fail "post-tidy site issuance retained a newtype constructor worker"
        case programSites program of
          [row] -> case IntMap.lookup (case siteWire row of TypeNodeId index -> fromIntegral index)
              (typeGraphNodes (programTypes program)) of
            Just (TypeRoot _ _ "Bool") -> pure ()
            actual -> fail ("raw request reply became a response wrapper: " ++ show actual)
          rows -> fail ("raw request lost its exact selected wire graph: " ++ show rows)
        case pmYieldSites target' of
          [site] | ysOrigin site == "HydratedSiteExpr.__result"
            , stType (ysAnswer site) == "Bool"
            , map stType (ysInputs site) == ["Char", "ResponseResult Bool"]
            , isJust (ysRequestTypeSignatures site) -> pure site
          actual -> fail ("hydrated sibling changed the lexical site/root/input arity: " ++ show actual)
  createDirectoryIfMissing True (work </> "Tidepool/Actors/Internal")
  createDirectoryIfMissing True (work </> "Tidepool/Agent/Reply")
  createDirectoryIfMissing True (work </> "Tidepool/Internal")
  copyFile "lib/Tidepool/Internal/RequestSite.hs" (work </> "Tidepool/Internal/RequestSite.hs")
  copyFile "test-source-boot/fixtures/HydratedSiteRequest.hs" requestPath
  copyFile "test-source-boot/fixtures/HydratedSiteReply.hs" replyPath
  copyFile "test-source-boot/fixtures/HydratedSiteExpr.hs" target
  cold <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty CertifyHomeProductsCompile
    Nothing target [work] Nothing
  originalSite <- evidence cold
  coldFixture <- capturePreparedFixture work cold
  writeGenuineCandidateManifestFor names work coldFixture
  warm <- compile (PreparedProducts (Just (manifest work))) Nothing
  unless (sortOn id (map candidateModule (pprAcceptedCandidates warm)) == sortOn id names
      && all (`notElem` preparedNames warm) names) $
    fail "hydrated sibling regression did not take native-candidate reuse"
  warmSite <- evidence warm
  unless (warmSite == originalSite) (fail "native-candidate hydration changed exact request-site identity")
  let env = prHscEnv (pprPipelineResult cold)
  scopePath <- writeGenuineCandidateLexicalScope names names work coldFixture
  let scope = emptySessionScope {ssRoot=work,ssExactScope=Just scopePath}
  exact <- compile (PreparedProducts Nothing) (Just scope)
  unless (all (`notElem` preparedNames exact) names) $
    fail "hydrated sibling regression recompiled an exact defining owner"
  exactSite <- evidence exact
  unless (exactSite == originalSite) (fail "exact hydration changed request-site identity")
  targetSource <- BSC.unpack <$> BS.readFile target
  writeFile target (T.unpack (T.replace "module HydratedSiteExpr where"
    "module HydratedSiteExpr (result) where" (T.pack targetSource)))
  let compilePrivate session = runPipelineSessionSelected (PreparedProducts (Just (manifest work)))
        Set.empty OriginalDeclarationCompile session target [work] Nothing
  privateCandidate <- compilePrivate Nothing
  privateExact <- compilePrivate (Just scope)
  forM_ [privateCandidate,privateExact] $ \prepared -> do
    unless (all (`notElem` preparedNames prepared) names) $
      fail "private capture regression recompiled a hydrated defining owner"
    privateInterface <- maybe (fail "private capture fixture lacks its target interface") pure
      (Map.lookup (mkModuleName "HydratedSiteExpr") (pprProductInterfaces prepared))
    unless (all ((/= "__result") . getOccString) (concatMap availNames (mi_exports privateInterface))) $
      fail "private capture root became a lexical module export"
    privateSite <- evidence prepared
    unless (privateSite == originalSite) (fail "private capture root changed its request-site identity")
  writeFile target targetSource
  home <- maybe (fail "hydrated sibling fixture lacks its original owner") pure
    (lookupHpt (hsc_HPT env) (mkModuleName requestName))
  let wrong = home {hm_iface=set_mi_module (mkModule (stringToUnit "other") (mkModuleName requestName)) (hm_iface home)}
      invalid = hscUpdateHPT (\table -> addToHpt table (mkModuleName requestName) wrong) env
  -- A same-spelling interface with another defining unit cannot authorize IDs
  -- whose Names still belong to the original owner.
  unless (Map.notMember "request" (resolvePreparedInterfaceSiblings invalid)) $
    fail "wrong defining interface owner authorized a sibling"
  surface <- case [binder | binder <- typeEnvIds (md_types (hm_details home)), getOccString binder == "request"] of
    [binder] -> pure binder
    _ -> fail "cold HPT lacks its genuine request surface Id"
  spec <- maybe (fail "cold HPT request did not match its declared surface module") pure (lookupPreparedVerb surface)
  let siblings = resolvePreparedInterfaceSiblings env
      arguments = map Core.Type [boolTy,charTy]
  case classifySiteOccurrence siblings spec surface arguments of
    Right _ -> pure ()
    Left _ -> fail "genuine cold HPT request/sibling pair was refused"
  sibling <- maybe (fail "cold HPT lacks its genuine request sibling Id") pure (Map.lookup "Tidepool.Actors.Internal.Agent.request" siblings)
  uniqueSupply <- mkSplitUniqSupply 's'
  let (foreignUnique,remaining) = takeUniqFromSupply uniqueSupply
      (surfaceUnique,remaining') = takeUniqFromSupply remaining
      (siblingUnique,_) = takeUniqFromSupply remaining'
      originalName = idName surface
      foreignSurface = setIdName surface (mkExternalName foreignUnique
        (mkModule (stringToUnit "other") (mkModuleName requestName))
        (nameOccName originalName) (nameSrcSpan originalName))
      unnamedSurface = setIdName surface (mkInternalName surfaceUnique
        (nameOccName originalName) (nameSrcSpan originalName))
      unnamedSibling = setIdName sibling (mkInternalName siblingUnique
        (nameOccName (idName sibling)) (nameSrcSpan (idName sibling)))
  -- Alter only the surface's defining unit; its occurrence, module and type
  -- remain identical to GHC's genuine request Id, and the home sibling is valid.
  foreignDependencies <- preparedExecutableDependencies env [] [foreignSurface]
  unless (map idName foreignDependencies == [idName foreignSurface]) $
    fail "dependency census replaced a foreign-unit surface with a home sibling"
  case classifySiteOccurrence siblings spec foreignSurface arguments of
    Left MismatchedSiblingUnit -> pure ()
    _ -> fail "a foreign-unit request surface acquired the valid home sibling"
  forM_ [(siblings,unnamedSurface),(Map.insert "Tidepool.Actors.Internal.Agent.request" unnamedSibling siblings,surface)] $ \(available,verb) ->
    case classifySiteOccurrence available spec verb arguments of
      Left MissingSiteOwner -> pure ()
      _ -> fail "a site pair without a defining module acquired sibling authority"
  source <- BSC.unpack <$> BS.readFile requestPath
  let withoutSibling = unlines (takeWhile (/= "{-# OPAQUE requestSited #-}") (lines source))
  writeFile requestPath withoutSibling
  missing <- compile (PreparedProducts Nothing) Nothing >>= targetModule
  unless (any (isInfixOf "missing generated site-aware sibling" . srMessage) (pmSiteRejections missing)) $
    fail "missing typed sibling did not remain a source rejection"
  writeFile requestPath (T.unpack (T.replace "RequestSite '[input, ResponseResult result] result" "Bool" (T.pack source)))
  incompatible <- compile (PreparedProducts Nothing) Nothing >>= targetModule
  unless (any (isInfixOf "RequestSite input or reply index" . srMessage) (pmSiteRejections incompatible)) $
    fail "incompatible typed sibling did not remain a source rejection"
  -- A captured owner may retain the exact nominal name and indices while
  -- changing the private value field. Reject it before synthesizing Core.
  writeFile requestPath source
  carrierSource <- readFile "lib/Tidepool/Internal/RequestSite.hs"
  writeFile (work </> "Tidepool/Internal/RequestSite.hs")
    (T.unpack (T.replace "RequestSite Int" "RequestSite Bool"
      (T.replace "requestSiteIdentity (RequestSite identity) = identity"
        "requestSiteIdentity _ = 0" (T.pack carrierSource))))
  malformed <- compile (PreparedProducts Nothing) Nothing >>= targetModule
  unless (null (pmYieldSites malformed)
      && any (isInfixOf "RequestSite constructor ABI must accept exactly one Int field" . srMessage)
        (pmSiteRejections malformed)) $
    fail "a malformed captured carrier field was admitted for Int injection"
  putStrLn "hydrated site siblings: 11 checks passed (native/exact, private native/exact, wrong interface owner, foreign surface unit, two missing owners, missing sibling, incompatible sibling, malformed carrier ABI)"

exactBashMetadata :: FilePath -> IO ()
exactBashMetadata effects = withTiming $ withScratch $ \work -> do
  let target = work </> "MetadataBashTarget.hs"
  copyFile "test-source-boot/fixtures/MetadataBashTarget.hs" target
  scopePath <- writeGenuineEmptyMetadataScope work
  let scope = emptySessionScope { ssRoot = work, ssExactScope = Just scopePath }
  withResidentPipelineSelected [work, "lib", effects] $ \compile -> do
    normal <- compile CheckedEnvironment Set.empty GeneralCompile Nothing target [] Nothing
    (checked, diagnostics) <- captureDiagnostics $
      compile CheckedEnvironment Set.empty GeneralCompile (Just scope) target [] Nothing
    let bashLinkable = hm_linkable <$> lookupHpt (hsc_HPT (crHscEnv checked)) (mkModuleName "Tidepool.QQ.Bash")
    unless (fmap renderType (crResultType checked) == Just "Command"
        && fmap renderType (crResultType normal) == fmap renderType (crResultType checked)
        && maybe False (\linkable -> isJust (homeMod_bytecode linkable)
          && isNothing (homeMod_object linkable)) bashLinkable
        && "tidepool-checked-reused-source module=Tidepool.QQ.Bash" `elem` lines diagnostics) $
      fail ("exact bash metadata lost GHC load bytecode or signature parity: normal="
        ++ show (fmap renderType (crResultType normal)) ++ " exact="
        ++ show (fmap renderType (crResultType checked)) ++ " diagnostics=" ++ diagnostics)
    native <- compile (PreparedProducts Nothing) Set.empty GeneralCompile (Just scope) target [] Nothing
    unless (fmap renderType (prResultType (pprPipelineResult native)) == Just "Command"
        && not (dependencyCacheSafe (preparedFreshDependencies native))
        && not (dependencySelectionComplete (preparedFreshDependencies native))) $
      fail "exact bash native compilation lost its quote or authorized ordinary source reuse"
  putStrLn "exact bash: GHC metadata parity, retained bytecode, native compilation and ordinary source reuse refusal passed"

-- Checked inputs and fresh native demand are independent of optional offers.
packageInputs :: IO ()
packageInputs = withScratch $ \work -> do
  forM_ ["OptionalRoot", "OptionalSupport", "OptionalAnchor", "OptionalWarmer", "OptionalWiredRoot", "OptionalWiredSupport", "OptionalPrimExt"] $ \name ->
    copyFile ("test-source-boot/fixtures" </> name ++ ".hs") (work </> name ++ ".hs")
  withResidentPipelineSelected [work] $ \compile -> do
    let root selection = compile selection Set.empty GeneralCompile Nothing
          (work </> "OptionalRoot.hs") [] Nothing
    (cold, coldLog) <- captureDiagnostics $ root (PreparedProducts Nothing)
    unless ("OptionalSupport" `notElem` preparedNames cold
        && " prepared_compiles=1 " `isInfixOf` coldLog) $
      fail "cold input fixture did not leave its unused support validation-only"
    warmer <- compile (PreparedProducts Nothing) Set.empty GeneralCompile Nothing
      (work </> "OptionalWarmer.hs") [] Nothing
    unless (null (pprAcceptedCandidates warmer)
        && all (`elem` preparedNames warmer) ["OptionalAnchor", "OptionalSupport"]
        && all (\name -> Map.member (mkModuleName name) (pprFinalizedModules warmer))
          ["OptionalAnchor", "OptionalSupport"]) $
      fail "warmer input fixture lacks both fresh finalized candidate owners"
    warmerFixture <- capturePreparedFixture work warmer
    writeGenuineCandidateManifestFor ["OptionalAnchor"] work warmerFixture
    (warm, warmLog) <- captureDiagnostics $ root (PreparedProducts (Just (manifest work)))
    unless (map candidateModule (pprAcceptedCandidates warm) == ["OptionalAnchor"]) $
      fail "warm input fixture did not admit its authenticated anchor candidate"
    unless (preparedNames warm == ["OptionalRoot"]
        && " prepared_compiles=1 " `isInfixOf` warmLog
        && not ("tidepool-canonical-frontend module=OptionalAnchor" `isInfixOf` warmLog)
        && Map.member (mkModuleName "OptionalSupport") (pprFinalizedModules warm)) $
      fail "accepted unrelated candidate expanded native demand or skipped source finalization"
    let anchorPath = work </> "OptionalAnchor.hs"
    anchorSource <- BS.readFile anchorPath
    BS.writeFile anchorPath (anchorSource <> BSC.pack "\n-- changed current source refuses the original offer\n")
    (refused, refusedLog) <- captureDiagnostics (root (PreparedProducts (Just (manifest work))))
      `finally` BS.writeFile anchorPath anchorSource
    unless (null (pprAcceptedCandidates refused)
        && preparedNames refused == ["OptionalRoot"]
        && " prepared_compiles=1 " `isInfixOf` refusedLog
        && all (`Map.member` pprFinalizedModules refused)
          (map mkModuleName ["OptionalAnchor", "OptionalSupport"])) $
      fail "refused candidate expanded native demand or skipped source checking"
    (demanded, demandLog) <- captureDiagnostics $
      compile (PreparedProducts (Just (manifest work))) Set.empty GeneralCompile Nothing
        (work </> "OptionalWarmer.hs") [] Nothing
    unless (map candidateModule (pprAcceptedCandidates demanded) == ["OptionalAnchor"]
        && Set.fromList (preparedNames demanded) == Set.fromList ["OptionalSupport", "OptionalWarmer"]
        && not ("tidepool-canonical-frontend module=OptionalAnchor" `isInfixOf` demandLog)
        && Map.member (mkModuleName "OptionalAnchor") (pprProductInterfaces demanded)) $
      fail "demanded candidate was ignored or replayed through its source/native frontend"
    certified <- compile (PreparedProducts (Just (manifest work))) Set.empty CertifyHomeProductsCompile Nothing
      (work </> "OptionalRoot.hs") [] Nothing
    let certifiedWork = pprPhasePreparationWork certified
    unless (passiveCandidateObservations certifiedWork == 1
        && passivePhasePreparations certifiedWork == 0
        && checkedPhasePreparations certifiedWork > 0)
      (fail ("all-module preparation replayed a passive candidate hook: " ++ show certifiedWork))
    unless (map candidateModule (pprAcceptedCandidates certified) == ["OptionalAnchor"]
        && Set.fromList (preparedNames certified) == Set.fromList ["OptionalSupport", "OptionalRoot"]) $
      fail "explicit certification failed to prepare the complete fresh source cohort"
    coldBody <- proof work "cold" cold
    warmBody <- proof work "warm" warm
    verifyCollectivePackageProof work cold
    case fst coldBody of
      CodecCheckedInputs owners closure -> do
        let direct = Set.fromList (concatMap snd owners)
            complete = Set.fromList closure
        unless (Set.size complete > Set.size direct) $
          fail "input fixture did not exercise transitive installed interface dependencies"
      _ -> fail "ordinary checked input fixture lacks a complete package proof"
    unless (normalized cold == normalized warm && coldBody == warmBody) $
      fail "optional native availability changed checked compilation inputs"
    putStrLn ("package-input-products cold=" ++ show (preparedNames cold)
      ++ " candidate=" ++ show (preparedNames warm)
      ++ " checked=" ++ show (length (dependencyModules (preparedFreshDependencies cold))))
    -- Both offers share the complete fresh warmer capture. This fixture
    -- checks input identity; mixed fresh/retained reissuance has separate owners.
    writeGenuineCandidateManifestFor ["OptionalAnchor", "OptionalSupport"] work warmerFixture
    (reused, sharedRootLog) <- captureDiagnostics $ root (PreparedProducts (Just (manifest work)))
    let offeredNames = ["OptionalAnchor", "OptionalSupport"]
        offeredPackages = [facts | name <- offeredNames
          , Just facts <- [Map.lookup (mkModuleName name) (pprPackageImports warmer)]]
        expectedRootPaths = Set.fromList (map packagePath (concatMap packageInterfaces offeredPackages))
        checks = counterTotal "package_preflight.root_requests" sharedRootLog
        reads = counterTotal "package_preflight.physical_reads" sharedRootLog
    unless (length offeredPackages == length offeredNames
        && not (Set.null expectedRootPaths)
        && reads == fromIntegral (Set.size expectedRootPaths) && checks > reads) $
      fail ("actual candidate preflight did not share physical roots while retaining independent checks: "
        ++ show (checks,reads,Set.size expectedRootPaths))
    unless (map candidateModule (pprAcceptedCandidates reused) == ["OptionalAnchor", "OptionalSupport"]) $
      fail "input fixture did not exercise authenticated candidate hydration"
    reusedBody <- proof work "candidate" reused
    unless (normalized cold == normalized reused && coldBody == reusedBody) $
      fail "accepted candidate lost its checked direct package inputs"
    -- Mutate only one genuine optional candidate's package witness. A bad
    -- alternative must not poison a viable owner, regardless of row order.
    originalManifest <- BS.readFile (manifest work)
    offered <- readModuleCandidates (manifest work) >>= either fail pure
    bad <- case filter ((== "OptionalSupport") . candidateModule) offered of
      [value] -> pure value
      _ -> fail "package alternative control lost its genuine support candidate"
    let factsFor name = maybe (fail "package alternative lacks compiler facts") pure
          (Map.lookup (mkModuleName name) (pprPackageImports warmer))
    anchorPackages <- factsFor "OptionalAnchor"
    supportPackages <- factsFor "OptionalSupport"
    sharedRoot <- case Set.toAscList (Set.intersection
        (Set.fromList (packageInterfaces anchorPackages))
        (Set.fromList (packageInterfaces supportPackages))) of
      value:_ -> pure value
      _ -> fail "optional candidates must share a genuine package witness"
    let alternateRoot = work </> "candidate-equal-byte-package.hi"
        badSidecar = work </> "candidate-conflicting-package.packages"
        badInterface = ExactIfaceArtifact (candidateUnit bad) (candidateModule bad)
          (candidateInterface bad) (candidateInterfaceSha256 bad) (candidateInterfaceRequirements bad)
    copyFile (packagePath sharedRoot) alternateRoot
    let badFacts = supportPackages {packageInterfaces =
          [if value == sharedRoot then value {packagePath=alternateRoot} else value
          | value <- packageInterfaces supportPackages]}
        badBytes = encodePackageImports badInterface badFacts
    BS.writeFile badSidecar badBytes
    term <- readCodecTerm (manifest work)
    (fields, rows) <- case term of
      TList values@[TString "TPMCAN",TString "12",_,_,TList values',_,_,TList [TString "fresh-files"]] ->
        pure (values,values')
      _ -> fail "optional package control requires its genuine durable candidate delivery"
    let replaceField index value values = take index values ++ [value] ++ drop (index+1) values
        change row = case row of
          TList values | length values == 17
            , take 2 values == [TString (T.pack (candidateUnit bad)),TString "OptionalSupport"] ->
              TList (replaceField 11 (TString (T.pack badSidecar))
                (replaceField 12 (TString (T.pack (digest badBytes))) values))
          _ -> row
        changedRows = map change rows
    unless (changedRows /= rows) (fail "optional package control did not change its intended witness")
    (forM_ [changedRows,reverse changedRows] $ \ordered -> do
      BS.writeFile (manifest work) (toStrictByteString (encodeTerm (TList (replaceField 4 (TList ordered) fields))))
      (selected,refusalLog) <- captureDiagnostics $ root (PreparedProducts (Just (manifest work)))
      unless (map candidateModule (pprAcceptedCandidates selected) == ["OptionalAnchor"]
          && counterTotal "candidate_admission.CandidatePackageSelection" refusalLog == 1) $
        fail "a conflicting optional package witness poisoned its viable peer or missed its owning refusal")
      `finally` BS.writeFile (manifest work) originalManifest
    let incompletePackages = Map.delete (mkModuleName "OptionalSupport") (pprPackageImports reused)
    requireUserError "compiler input missing candidate package owner"
      "compiler input proof lacks complete checked package-import owners"
      (proofWithPackages work "missing-owner" reused incompletePackages)
    let wiredRoot selection purpose = compile selection Set.empty purpose Nothing
          (work </> "OptionalWiredRoot.hs") [] Nothing
    wired <- wiredRoot (PreparedProducts Nothing) CertifyHomeProductsCompile
    wiredBody <- proof work "wired-fresh" wired
    case fst wiredBody of
      CodecUnsupportedWired "main" "OptionalWiredSupport" unit name
        | unit == unitString (moduleUnit gHC_PRIM)
        , name == moduleNameString (moduleName gHC_PRIM) -> pure ()
      _ -> do
        observed <- compile (PreparedProducts Nothing) Set.empty GeneralCompile Nothing
          (work </> "OptionalWiredSupport.hs") [] Nothing
        let imported = Map.keys (imp_mods (tcg_imports (prTargetTcGblEnv (pprPipelineResult observed))))
        fail ("direct compiler-provided input lacked its typed unsupported category: body="
          ++ take 512 (show wiredBody) ++ " checked-imports="
          ++ show [(dependencyModuleName node, map dependencyImportName (dependencyModuleImports node))
            | node <- dependencyModules (preparedFreshDependencies wired)]
          ++ " resolved-imports=" ++ show [(unitString (moduleUnit owner),
              moduleNameString (moduleName owner), owner == gHC_PRIM) | owner <- imported])
    wiredFixture <- capturePreparedFixture work wired
    writeGenuineCandidateManifestFor ["OptionalWiredSupport"] work wiredFixture
    wiredCandidates <- readModuleCandidates (manifest work) >>= either fail pure
    wiredCandidate <- case filter ((== "OptionalWiredSupport") . candidateModule) wiredCandidates of
      [candidate] -> pure candidate
      _ -> fail "wired input fixture lacks one genuinely issued support candidate"
    verifyPackageSidecar wiredCandidate (prHscEnv (pprPipelineResult wired))
    wiredReused <- wiredRoot (PreparedProducts (Just (manifest work))) GeneralCompile
    unless (map candidateModule (pprAcceptedCandidates wiredReused) == ["OptionalWiredSupport"]) $
      fail "wired input fixture did not exercise authenticated candidate hydration"
    wiredReusedBody <- proof work "wired-candidate" wiredReused
    unless (wiredBody == wiredReusedBody) $
      fail "candidate hydration changed compiler-provided input classification"
    primExt <- compile (PreparedProducts Nothing) Set.empty GeneralCompile Nothing
      (work </> "OptionalPrimExt.hs") [] Nothing
    imports <- maybe (fail "primitive extension lacks checked import evidence") pure
      (Map.lookup (mkModuleName "OptionalPrimExt") (pprPackageImports primExt))
    unless (null (compilerProvided imports) && any ((== "GHC.Prim.Ext") . packageModule) (packageInterfaces imports)) $
      fail "primitive extension was confused with the compiler-provided primitive"
    proof work "primitive-extension" primExt >>= \case
      (CodecCheckedInputs _ _,_) -> pure ()
      _ -> fail "real primitive-extension interface did not retain a complete input proof"
  putStrLn "package inputs: absent/accepted/refused offers preserve native demand and checked closure; demanded candidate, explicit certification, package roots and omission refusals passed"
  where
    normalized result = encodeDependencyEvidence ((preparedFreshDependencies result)
      { dependencyModules = sortOn (\node -> (dependencyModuleUnit node, dependencyModuleName node))
          [node { dependencyModuleProduct = ProductInterfaceOnly }
          | node <- dependencyModules (preparedFreshDependencies result)] })
    proof work label result = proofWithPackages work label result (pprPackageImports result)
    proofWithPackages work label result packages = do
      let directory = work </> ("input-proof-" ++ label)
          evidence = preparedFreshDependencies result
      createDirectory directory
      BS.writeFile (directory </> "dependencies.json") (encodeDependencyEvidence evidence)
      writeCompileInputProof directory (prHscEnv (pprPipelineResult result)) evidence packages
      let inputPath = directory </> "compiler-inputs.cbor"
      readCompilerInputCodecFacts directory inputPath (directory </> "dependencies.json")

sessionNativeBodyDemand :: IO ()
sessionNativeBodyDemand = withTiming $ withScratch $ \work -> do
  forM_ ["OptionalRoot", "OptionalSupport", "OptionalAnchor", "OptionalWarmer"] $ \name ->
    copyFile ("test-source-boot/fixtures" </> name ++ ".hs") (work </> name ++ ".hs")
  candidateProducer <- runPipelineSelected (PreparedProducts Nothing)
    (work </> "OptionalWarmer.hs") [work]
  candidateFixture <- capturePreparedFixture work candidateProducer
  writeGenuineCandidateManifestFor ["OptionalAnchor"] work candidateFixture
  writeFile (work </> "OptionalRoot.hs") $ unlines
    [ "module OptionalRoot where"
    , "import OptionalSupport ()"
    , "import OptionalAnchor ()"
    , "import Tidepool.Session.Val.G2 (x)"
    , "result :: Int"
    , "result = x - 41"
    ]
  writeFile (work </> "OptionalWarmer.hs") $ unlines
    [ "module OptionalWarmer where"
    , "import OptionalSupport"
    , "import OptionalAnchor"
    , "import Tidepool.Session.Val.G2 (x)"
    , "result :: Int"
    , "result = if optional then anchor + x else 0"
    ]
  copyFile "test-source-boot/fixtures/CheckedValueConsumer.hs" (work </> "CheckedValueConsumer.hs")
  let valueSource = work </> "Tidepool/Session/Val/G2.hs"
  createDirectoryIfMissing True (takeDirectory valueSource)
  copyFile "test-source-boot/fixtures/CheckedValueG2.hs" valueSource
  valueProducer <- runPipelineSelected (PreparedProducts Nothing)
    (work </> "CheckedValueConsumer.hs") [work]
  valueOwner <- maybe (fail "session tier fixture omitted its value owner") pure
    (parseValModule "Tidepool.Session.Val.G2")
  valueIface <- maybe (fail "session tier fixture omitted its value interface") pure
    (Map.lookup (mkModuleName "Tidepool.Session.Val.G2") (pprProductInterfaces valueProducer))
  writeBinIface (targetProfile (hsc_dflags (prHscEnv (pprPipelineResult valueProducer))))
    QuietBinIFace NormalCompression (sessionHiPath work valueOwner) valueIface
  renameFile valueSource (valueSource ++ ".retained-source")
  let scope = emptySessionScope {ssRoot=work, ssValIfaces=[valueOwner]}
      compileTarget compile offer name = compile (PreparedProducts offer) Set.empty GeneralCompile
        (Just scope) (work </> name) [work] Nothing
      injectedValueOwner result = isJust (lookupHpt
        (hsc_HPT (prHscEnv (pprPipelineResult result))) (mkModuleName "Tidepool.Session.Val.G2"))
  withResidentPipelineSelected [work] $ \compile -> do
    first <- compileTarget compile Nothing "OptionalRoot.hs"
    unless (preparedNames first == ["OptionalRoot"]
        && injectedValueOwner first
        && fmap renderType (prResultType (pprPipelineResult first)) == Just "Int"
        && all (`Map.member` pprFinalizedModules first)
          (map mkModuleName ["OptionalSupport", "OptionalAnchor"])) $
      fail ("session request prepared unrelated native bodies or skipped source finalization: "
        ++ show (preparedNames first))
    offered <- compileTarget compile (Just (manifest work)) "OptionalRoot.hs"
    unless (preparedNames offered == ["OptionalRoot"]
        && map candidateModule (pprAcceptedCandidates offered) == ["OptionalAnchor"]
        && injectedValueOwner offered
        && Map.member (mkModuleName "OptionalSupport") (pprFinalizedModules offered)) $
      fail "session candidate expanded native demand or lost checked source/value owners"
    later <- compileTarget compile (Just (manifest work)) "OptionalWarmer.hs"
    unless (Set.fromList (preparedNames later) == Set.fromList ["OptionalWarmer", "OptionalSupport"]
        && map candidateModule (pprAcceptedCandidates later) == ["OptionalAnchor"]
        && injectedValueOwner later
        && fmap renderType (prResultType (pprPipelineResult later)) == Just "Int"
        && Map.member (mkModuleName "OptionalSupport") (pprFinalizedModules later)) $
      fail ("later session request did not activate its newly demanded source bodies: "
        ++ show (preparedNames later))
    writeFile (work </> "OptionalSupport.hs") "module OptionalSupport where\noptional ::\n"
    refused <- try (compileTarget compile (Just (manifest work)) "OptionalRoot.hs")
      :: IO (Either SomeException PreparedPipelineResult)
    unless (case refused of Left _ -> True; Right _ -> False) $
      fail "session demand skipped invalid source in an unused imported module"
  putStrLn "session native bodies: absent/accepted offers keep unused imports checked and validation-only; later demand prepares complete source bodies; malformed unused source refuses"

-- Reuse real compiled owner bytes and real installed roots. Copies plus an
-- isolated finder make mutation tests local without changing the Nix packages.
verifyCollectivePackageProof :: FilePath -> PreparedPipelineResult -> IO ()
verifyCollectivePackageProof work prepared = withTiming $ do
  let producer = prHscEnv (pprPipelineResult prepared)
      installed = Set.toAscList (Set.fromList
        (concatMap packageInterfaces (Map.elems (pprPackageImports prepared))))
  selected <- case installed of
    first:second:_ -> pure [first,second]
    _ -> fail "package proof fixture needs two distinct installed owners"
  finder <- initFinderCache
  mutable <- forM (zip [0 :: Int ..] selected) $ \(index, root) -> do
    let owner = mkModule (stringToUnit (packageUnit root)) (mkModuleName (packageModule root))
        path = work </> ("package-proof-root-" ++ show index ++ ".hi")
    (_, location) <- readPackageInterface producer owner >>= either (fail . show) pure
    bytes <- BS.readFile (packagePath root)
    BS.writeFile path bytes
    addModuleToFinder finder (GWIB owner NotBoot) (location { ml_hi_file = path })
    pure (root { packagePath = path }, location { ml_hi_file = path }, bytes)
  (root, location, rootBytes) <- case mutable of
    first:_ -> pure first
    _ -> fail "package proof lost its mutable installed owners"
  resolverCalls <- newIORef (0 :: Int)
  let observedFinder = finder { lookupFinderCache = \owner -> do
        modifyIORef' resolverCalls (+1)
        lookupFinderCache finder owner }
      environment = producer { hsc_FC = observedFinder }
      roots = [selectedRoot | (selectedRoot,_,_) <- mutable]
      firstRoot = root
      count :: String -> String -> Integer
      count = counterTotal
      requireRight label = \case
        Right () -> pure ()
        Left reason -> fail (label ++ " refused: " ++ reason)
      requireLeft label = \case
        Left _ -> pure ()
        Right () -> fail (label ++ " admitted changed proof inputs")
  let sharedChecks = 8
      installedOwnerFor root = mkModule (stringToUnit (packageUnit root)) (mkModuleName (packageModule root))
  writeIORef resolverCalls 0
  (stageResults, stageLog) <- captureDiagnostics $ withPackageRootObservations environment $ \stage ->
    mapM (validatePackageImportRootWithin stage) (replicate sharedChecks firstRoot)
  mapM_ (requireRight "shared read-only package stage") stageResults
  calls <- readIORef resolverCalls
  unless (calls == sharedChecks
      && count "package_preflight.root_requests" stageLog == fromIntegral sharedChecks
      && count "package_preflight.physical_reads" stageLog == 1
      && count "package_preflight.physical_bytes" stageLog == fromIntegral (BS.length rootBytes)) $
    fail "package observation sharing skipped resolution or repeated physical reads"
  (_,referenceLog) <- captureDiagnostics $ forM_ [1..sharedChecks] $ \_ ->
    validatePackageImportRoot environment firstRoot >>= requireRight "independent old-policy reference"
  unless (length (counterValues ("hash_bytes.package_root." ++ packageSha256 firstRoot) referenceLog) == sharedChecks) $
    fail "old independent root policy did not calibrate the repeated physical work"
  let equalPath = work </> "package-stage-equal-bytes.hi"
      alternateExpected = firstRoot {packagePath=equalPath}
  BS.writeFile equalPath rootBytes
  forM_ [[firstRoot,alternateExpected],[alternateExpected,firstRoot]] $ \expected -> do
    results <- withPackageRootObservations environment $ \stage -> mapM (validatePackageImportRootWithin stage) expected
    unless (map (either (const False) (const True)) results == map (==firstRoot) expected) $
      fail "optional conflicting package witnesses shared acceptance instead of only observations"
  (_,changedPathLog) <- captureDiagnostics $ withPackageRootObservations environment $ \stage -> do
    packageImportRootWithin stage (installedOwnerFor firstRoot) >>= \case
      Right actual | actual == firstRoot -> pure ()
      _ -> fail "package observation did not preserve the exact selected witness"
    addModuleToFinder finder (GWIB (installedOwnerFor firstRoot) NotBoot) (location {ml_hi_file=equalPath})
    (do
      validatePackageImportRootWithin stage firstRoot >>= requireLeft "equal-byte changed resolved path"
      validatePackageImportRootWithin stage alternateExpected >>= requireRight "new exact selected path")
      `finally` addModuleToFinder finder (GWIB (installedOwnerFor firstRoot) NotBoot) location
  unless (count "package_preflight.physical_reads" changedPathLog == 2) $
    fail "equal bytes at different selected paths incorrectly shared a physical observation"
  interface <- maybe (fail "package proof lacks the compiled owning interface") pure
    (Map.lookup (mkModuleName "OptionalRoot") (pprProductInterfaces prepared))
  let ownerPath = work </> "package-proof-owner.hi"
  writeBinIface (targetProfile (hsc_dflags producer)) QuietBinIFace NormalCompression ownerPath interface
  ownerBytes <- BS.readFile ownerPath
  let owner = mi_module interface
      artifact = ExactIfaceArtifact (unitString (moduleUnit owner))
        (moduleNameString (moduleName owner)) ownerPath (digest ownerBytes) []
      sidecar label iface evidence = do
        let path = work </> ("package-proof-" ++ label ++ ".packages")
            bytes = encodePackageImports iface (PackageImportEvidence evidence [])
        BS.writeFile path bytes
        pure (iface,path,digest bytes)
  fanout <- forM [1 :: Int .. 64] $ \index -> do
    let path = work </> ("package-proof-owner-" ++ show index ++ ".hi")
    BS.writeFile path ownerBytes
    sidecar ("fanout-" ++ show index) (artifact { exactPath = path }) [firstRoot]
  firstWitness <- case fanout of
    first:_ -> pure first
    _ -> fail "package proof lost its fanout owner fixtures"
  scopePath <- writeGenuineEmptyMetadataScope work
  empty <- readExactScope scopePath >>= either fail pure
  (admitted,admissionDiagnostics) <- captureDiagnostics
    (extendExactScopeInputs empty [(firstWitness,LexicalJoinEvidence)] >>= either fail pure)
  unless (count "package_proof.sidecar_decodes" admissionDiagnostics == 1) $
    fail "input extension did not decode its new authenticated sidecar once"
  let (firstArtifact,firstSidecar,firstSidecarSha) = firstWitness
  forM_ [1::Int .. 3] $ \_ -> do
    writeIORef resolverCalls 0
    let noDecodeCounters = ["package_proof.sidecar_decodes","exact_scope.certificate_decodes"
          ,"package_proof.union_extensions"]
        interfaceReadCounter = "hash_bytes.observed_file." ++ exactSha256 firstArtifact
        sidecarReadCounter = "hash_bytes.observed_file." ++ firstSidecarSha
    (result,proofEvidence,_) <- captureDiagnosticsWithCounters
      [(name,1) | name <- noDecodeCounters ++ [interfaceReadCounter,sidecarReadCounter]]
      (revalidateExactScope environment admitted)
    requireRight "admitted input snapshot" result
    calls <- readIORef resolverCalls
    unless (calls == 1
        && all (\name -> fmap sum (capturedDiagnosticCounterValues proofEvidence name) == Just 0) noDecodeCounters
        && capturedDiagnosticCounterValues proofEvidence interfaceReadCounter == Just []
        && capturedDiagnosticCounterValues proofEvidence sidecarReadCounter == Just []) $
      fail "warm proof reread captured interface/sidecar bytes or skipped current Finder"
  -- Add a second real compiled owner and a previously absent installed root.
  secondInterface <- maybe (fail "snapshot extension lacks its compiled support interface") pure
    (Map.lookup (mkModuleName "OptionalSupport") (pprProductInterfaces prepared))
  let secondOwner = mi_module secondInterface
      secondPath = work </> "package-proof-new-owner.hi"
  writeBinIface (targetProfile (hsc_dflags producer)) QuietBinIFace NormalCompression secondPath secondInterface
  secondBytes <- BS.readFile secondPath
  let secondArtifact = ExactIfaceArtifact (unitString (moduleUnit secondOwner))
        (moduleNameString (moduleName secondOwner)) secondPath (digest secondBytes) []
  secondRoot <- case roots of
    _:value:_ -> pure value
    _ -> fail "snapshot extension lacks its second installed root"
  secondWitness <- sidecar "new-owner" secondArtifact [secondRoot]
  (extended,extensionDiagnostics) <- captureDiagnostics
    (extendExactScopeInputs admitted [(secondWitness,LexicalJoinEvidence)] >>= either fail pure)
  unless (scopeInterfaces extended == [firstWitness,secondWitness]
      && count "package_proof.sidecar_decodes" extensionDiagnostics == 1) $
    fail "input extension reordered old rows or redecoded old sidecars"
  writeIORef resolverCalls 0
  revalidateExactScope environment extended >>= requireRight "extended root union"
  readIORef resolverCalls >>= \calls -> unless (calls == 2) (fail "extension omitted its new installed root")
  conflictWitness <- sidecar "new-owner-conflict" secondArtifact [firstRoot {packagePath=ownerPath}]
  conflictResult <- extendExactScopeInputs admitted [(conflictWitness,LexicalJoinEvidence)]
  unless (either (const True) (const False) conflictResult) (fail "extension admitted conflicting root union")
  revalidateExactScope environment admitted >>= requireRight "old snapshot after failed extension"
  firstInterfaceBytes <- BS.readFile (exactPath firstArtifact)
  firstSidecarBytes <- BS.readFile firstSidecar
  forM_ [("captured interface",exactPath firstArtifact),("captured sidecar",firstSidecar)] $ \(label,path) ->
    bracket (BS.readFile path) (BS.writeFile path) $ \_ -> do
      BS.writeFile path "changed after input admission"
      revalidateExactScope environment admitted >>= requireRight (label ++ " source path changed after admission")
      heldInterface <- scopeInterfaceBytes admitted firstArtifact
      heldSidecar <- scopeOriginalBytes admitted firstSidecar firstSidecarSha
      unless (heldInterface == firstInterfaceBytes && heldSidecar == firstSidecarBytes)
        (fail "scope did not retain admitted interface and sidecar payloads")
  bracket (BS.readFile (packagePath firstRoot)) (BS.writeFile (packagePath firstRoot)) $ \_ -> do
    BS.writeFile (packagePath firstRoot) "changed after input admission"
    revalidateExactScope environment admitted >>= requireLeft "current installed package root mutation"
  let snapshotAlternate = work </> "snapshot-alternate.hi"
      snapshotOwner = mkModule (stringToUnit (packageUnit firstRoot)) (mkModuleName (packageModule firstRoot))
  BS.writeFile snapshotAlternate rootBytes
  addModuleToFinder finder (GWIB snapshotOwner NotBoot) (location {ml_hi_file=snapshotAlternate})
  revalidateExactScope environment admitted >>= requireLeft "snapshot current Finder selection"
  validateExactScopeEnvironment environment admitted >>= requireLeft "current environment package selection"
  addModuleToFinder finder (GWIB snapshotOwner NotBoot) location
  revalidateExactScope environment admitted >>= requireRight "snapshot restored current Finder"
  validateExactScopeEnvironment environment admitted >>= requireRight "restored environment package selection"
  forM_ [1,8,64] $ \size -> do
    writeIORef resolverCalls 0
    (result, diagnostics) <- captureDiagnostics (revalidatePackageImports environment (take size fanout))
    requireRight "overlapping package roots" result
    calls <- readIORef resolverCalls
    unless (calls == 1
      && count "package_proof.authenticated_sidecars" diagnostics == fromIntegral size
      && count "package_proof.staged_references" diagnostics == fromIntegral size
      && count "package_proof.staged_full_witnesses" diagnostics == 1) $
      fail "collective proof repeated resolution or skipped owning authentication"
    putStrLn ("package proof fanout=" ++ show size ++ " full_witnesses=1 resolver_calls=" ++ show calls)
  separate <- forM (zip [1 :: Int ..] roots) $ \(index, selectedRoot) ->
    sidecar ("distinct-" ++ show index) artifact [selectedRoot]
  writeIORef resolverCalls 0
  revalidatePackageImports environment separate >>= requireRight "distinct package roots"
  readIORef resolverCalls >>= \calls -> unless (calls == 2) (fail "distinct owners were collapsed")
  copied <- sidecar "same-owner-other-path" artifact [firstRoot { packagePath = ownerPath }]
  changedSha <- sidecar "same-owner-other-sha" artifact [firstRoot { packageSha256 = replicate 64 '0' }]
  forM_ [copied,changedSha] $ \conflict -> do
    writeIORef resolverCalls 0
    revalidatePackageImports environment [firstWitness,conflict] >>= requireLeft "conflicting full witness"
    readIORef resolverCalls >>= \calls -> unless (calls == 0) (fail "conflicting proof reached package resolution")
  malformed <- forM [("duplicate-root",[firstRoot,firstRoot]),
    ("ambiguous-owner",[firstRoot,firstRoot { packagePath = ownerPath }]),
    ("relative-path",[firstRoot { packagePath = "relative.hi" }])] $ \(label,evidence) ->
      sidecar label artifact evidence
  forM_ malformed $ \witness ->
    revalidatePackageImports environment [witness] >>= requireLeft "malformed package sidecar"
  otherUnit <- sidecar "same-content-other-unit" artifact
    [firstRoot { packageUnit = "not-the-selected-package-unit" }]
  (unitResult, unitDiagnostics) <- captureDiagnostics
    (revalidatePackageImports environment [firstWitness,otherUnit])
  requireLeft "unresolved equal-content owner" unitResult
  unless (count "package_proof.staged_full_witnesses" unitDiagnostics == 2) $
    fail "equal-content owners in different units were collapsed during staging"
  withPackageRootObservations environment $ \stage ->
    validatePackageImportRootWithin stage firstRoot >>= requireRight "preflight before publication mutation"
  bracket (BS.readFile (packagePath firstRoot)) (BS.writeFile (packagePath firstRoot)) $ \_ -> do
    BS.writeFile (packagePath firstRoot) "changed between preflight and publication"
    withPackageRootObservations environment (\stage -> validatePackageImportRootWithin stage firstRoot)
      >>= requireLeft "fresh stage after mutation"
    revalidatePackageImports environment [firstWitness] >>= requireLeft "publication after preflight mutation"
  let proof = take 8 fanout
  (lastArtifact,lastSidecar,_) <- case reverse proof of
    lastWitness:_ -> pure lastWitness
    _ -> fail "package proof lost its mutation fixtures"
  sidecarBytes <- BS.readFile lastSidecar
  forM_ [("sidecar",lastSidecar,sidecarBytes),("owning interface",exactPath lastArtifact,ownerBytes)] $ \(label,path,bytes) -> do
    stamp <- getModificationTime path
    BS.writeFile path "changed proof bytes"
    setModificationTime path stamp
    writeIORef resolverCalls 0
    revalidatePackageImports environment proof >>= requireLeft label
    readIORef resolverCalls >>= \calls -> unless (calls == 0) (fail "partially authenticated owners reached resolution")
    retained <- BS.readFile path
    unless (retained == "changed proof bytes") (fail "proof refusal changed its input")
    BS.writeFile path bytes
    revalidatePackageImports environment proof >>= requireRight ("restored " ++ label)
  stamp <- getModificationTime (packagePath root)
  BS.writeFile (packagePath root) "changed selected root"
  setModificationTime (packagePath root) stamp
  revalidatePackageImports environment proof >>= requireLeft "same-path package mutation"
  removeFile (packagePath root)
  revalidatePackageImports environment proof >>= requireLeft "missing selected root"
  BS.writeFile (packagePath root) rootBytes
  revalidatePackageImports environment proof >>= requireRight "restored selected root"
  let alternate = work </> "package-proof-alternate.hi"
      installedOwner = mkModule (stringToUnit (packageUnit root)) (mkModuleName (packageModule root))
  BS.writeFile alternate rootBytes
  alternateExpected <- sidecar "alternate-expected" artifact [root { packagePath = alternate }]
  revalidatePackageImports environment [alternateExpected] >>= requireLeft "alternate expected path"
  addModuleToFinder finder (GWIB installedOwner NotBoot) (location { ml_hi_file = alternate })
  revalidatePackageImports environment proof >>= requireLeft "changed current finder selection"
  addModuleToFinder finder (GWIB installedOwner NotBoot) location
  entered <- newEmptyMVar
  gate <- newEmptyMVar :: IO (MVar ())
  settled <- newEmptyMVar
  cancellationCalls <- newIORef (0 :: Int)
  let blocked = environment { hsc_FC = finder { lookupFinderCache = \selectedOwner -> do
        modifyIORef' cancellationCalls (+1)
        calls <- readIORef cancellationCalls
        when (calls == 2) $ do
          putMVar entered ()
          takeMVar gate
        lookupFinderCache finder selectedOwner } }
  bracket (forkIO ((try (revalidatePackageImports blocked separate) :: IO (Either SomeException (Either String ()))) >>= putMVar settled)) killThread $ \thread -> do
    timeout 1000000 (takeMVar entered) >>= \case
      Nothing -> fail "package cancellation fixture never reached its second root"
      Just () -> pure ()
    readIORef cancellationCalls >>= \calls ->
      unless (calls == 2) (fail "package cancellation did not follow one validated root")
    killThread thread
    timeout 1000000 (takeMVar settled) >>= \case
      Just (Left exception) | fromException exception == Just ThreadKilled -> pure ()
      _ -> fail "collective proof swallowed cancellation or returned success"
  BS.writeFile (packagePath root) "changed after cancellation"
  revalidatePackageImports environment proof >>= requireLeft "next proof after cancellation"
  BS.writeFile (packagePath root) rootBytes
  revalidatePackageImports environment proof >>= requireRight "restored proof after cancellation"
  BS.writeFile alternate rootBytes
  renameFile alternate (packagePath root)
  revalidatePackageImports environment proof >>= requireRight "same-byte replacement"
  putStrLn "collective-package-proof scenarios=23 assertion_groups=7 status=passed"

-- Mutated fixtures retain their bytes; only the owning sidecar reader decides
-- whether old, cross-owner or unknown compiler facts can be admitted.
verifyPackageSidecar :: ModuleCandidate -> HscEnv -> IO ()
verifyPackageSidecar candidate environment = do
  let path = candidateInterface candidate
      packages = candidatePackageImports candidate
      artifact = ExactIfaceArtifact (candidateUnit candidate) (candidateModule candidate)
        path (candidateInterfaceSha256 candidate) (candidateInterfaceRequirements candidate)
  original <- BS.readFile packages
  unless (digest original == candidatePackageImportsSha256 candidate) $
    fail "wired candidate package sidecar changed after issuance"
  term <- either (fail . show) (pure . snd)
    (deserialiseFromBytes decodeTerm (BSL.fromStrict original))
  case term of
    TList [magic, TString "2", owner, installed, TList [TList [category, unit, _]]] -> do
      let variants =
            [ ("legacy", TList [magic, TString "1", owner, installed])
            , ("unknown", TList [magic, TString "2", owner, installed,
                TList [TList [category, unit, TString "GHC.Prim.Ext"]]]) ]
      forM_ variants $ \(label, changed) -> do
        let bytes = toStrictByteString (encodeTerm changed)
            changedPath = packages ++ "." ++ label
        BS.writeFile changedPath bytes
        readPackageImports changedPath (digest bytes) artifact >>= \case
          Left _ -> pure ()
          Right _ -> fail ("sidecar admitted " ++ label ++ " compiler-provided evidence")
        revalidatePackageImports environment [(artifact, changedPath, digest bytes)] >>= \case
          Left _ -> pure ()
          Right _ -> fail ("collective proof admitted " ++ label ++ " compiler-provided evidence")
        retained <- BS.readFile changedPath
        unless (retained == bytes) (fail "sidecar refusal changed retained input bytes")
      readPackageImports packages (digest original) (artifact { exactModule = "WrongOwner" }) >>= \case
        Left _ -> pure ()
        Right _ -> fail "sidecar admitted another checked interface owner"
      readPackageImports packages (digest original) (artifact { exactSha256 = replicate 64 '0' }) >>= \case
        Left _ -> pure ()
        Right _ -> fail "sidecar admitted another checked interface digest"
      forM_ [artifact { exactModule = "WrongOwner" }, artifact { exactSha256 = replicate 64 '0' }] $ \changed ->
        revalidatePackageImports environment [(changed,packages,digest original)] >>= \case
          Left _ -> pure ()
          Right _ -> fail "collective proof admitted changed owning interface identity"
      putStrLn "collective-package-sidecar-negative scenarios=4 status=passed"
    _ -> fail "wired candidate sidecar lacked its typed v2 compiler evidence"

selectedHomeInstanceEdges :: IO ()
selectedHomeInstanceEdges = withScratch $ \work -> do
  forM_ ["InstanceOwner", "InstanceRelay", "InstanceConsumer"] $ \name ->
    copyFile ("test-source-boot/fixtures" </> name ++ ".hs") (work </> name ++ ".hs")
  cold <- runPipelineSelected (PreparedProducts Nothing)
    (work </> "InstanceConsumer.hs") [work]
  let evidence = preparedFreshDependencies cold
      producer = prHscEnv (pprPipelineResult cold)
      consumers = [node | node@(ModuleNode _ summary) <- mgModSummaries' (hsc_mod_graph producer)
        , ms_mod_name summary == mkModuleName "InstanceConsumer"]
  verifyPackageAndRetainedWitnesses cold
  lexical <- forM ["InstanceOwner", "InstanceRelay"] $ \name -> do
    requirements <- either fail pure (preparedHomeRequirements cold "main" name)
    unless (preparedExactCompilation cold == Nothing
        && selectedFreshHomeRequirements evidence "main" name == Right requirements) $
      fail "source-only prepared requirements differ from their fresh dependency view"
    pure (ExactIfaceArtifact "main" name (work </> name ++ ".hi") "" requirements, requirements)
  unless (map snd lexical == [[], [("main", "InstanceOwner")]]) $
    fail "selected home receipt omitted the transitive instance owner or admitted a package import"
  let altered = evidence { dependencyModules =
        [node { dependencyModuleSource = "missing-owner.hs" }
        | node <- dependencyModules evidence] }
  case selectedFreshHomeRequirements altered "main" "InstanceRelay" of
    Left _ -> pure ()
    Right _ -> fail "selected home receipt accepted an unmatched source owner"
  libdir <- getLibdir
  runGhc (Just libdir) $ do
    rebuilt <- liftIO (ghcOracleLexicalEnvironment (mkModuleGraph consumers) lexical noCheckedValueImports producer)
    setSession =<< either (liftIO . fail) pure rebuilt
    case consumers of
      [ModuleNode _ summary] -> do
        _ <- parseModule summary >>= typecheckModule
        pure ()
      _ -> liftIO (fail "instance graph lacks one source consumer")
  putStrLn "selected home instance edges: transitive instance, package exclusion and owner mismatch passed"

verifyPackageAndRetainedWitnesses :: PreparedPipelineResult -> IO ()
verifyPackageAndRetainedWitnesses prepared = withScratch $ \component -> do
  let producer = prHscEnv (pprPipelineResult prepared)
      evidence = preparedFreshDependencies prepared
      package = SymbolIdentity "ghc-internal" "GHC.Internal.Base" "value" "map" Nothing
      home = SymbolIdentity "main" "InstanceConsumer" "value" "result" Nothing
      global identity generation = GlobalDecl identity LiftedRefRep Nothing False generation
      program globals = WireProgram
        { programEnvelope = ProgramEnvelope schemaVersion "test" "matched" executionAbiVersion
            (TargetDescriptor X86_64 LittleEndian 64 64 "sysv64" [])
        , programSignatures = [], programGlobals = globals, programConstructors = []
        , programOperations = [], programBindings = [], programEntry = ValueId 0
        , programTypes = TypeGraph IntMap.empty IntMap.empty, programSites = [], programConstructorReplies = [], programJsonLayout = Nothing }
  let interfacePath = component </> "structural-package-references.hi"
  iface <- maybe (fail "structural package references lost their completed HOME interface") pure
    (Map.lookup (mkModuleName "InstanceOwner") (pprProductInterfaces prepared))
  requirements <- either fail pure (preparedHomeRequirements prepared "main" "InstanceOwner")
  unless (null requirements && null (homeInterfaceUsageOwners producer iface)) $
    fail "structural package reference fixture requires an actual HOME leaf interface"
  writeBinIface (targetProfile (hsc_dflags producer)) QuietBinIFace NormalCompression interfacePath iface
  interfaceBytes <- BS.readFile interfacePath
  source <- case [dependencyModuleSource row | row <- dependencyModules evidence
      , dependencyModuleName row == "InstanceOwner", not (dependencyModuleBoot row)] of
    [path] -> pure path
    _ -> fail "structural package references require the actual compiled HOME source"
  sourceBytes <- BS.readFile source
  let sidecar = encodePackageImports
        (ExactIfaceArtifact "main" "InstanceOwner" interfacePath (digest interfaceBytes) [])
        emptyPackageImports
  BS.writeFile (interfacePath ++ ".packages") sidecar
  base <- structuralCandidate component
  -- These groups exercise DATA reference framing only. Real interface/source
  -- custody does not turn them into an executable package target.
  let candidate globals = do
        let ownerProgram = program globals
        references <- forM (programGlobals ownerProgram) $ \global -> do
          signature <- traverse (\(SignatureId index) ->
            case drop (fromIntegral index) (programSignatures ownerProgram) of
              actual : _ -> pure actual
              [] -> fail "structural package reference has an absent owning program signature")
            (globalEntrySignature global)
          pure (CandidateGlobal (globalIdentity global) (globalRep global) signature
            (globalRequiredEvaluated global) (fromIntegral <$> globalRequiredGeneration global))
        pure base
          { candidateUnit = "main", candidateModule = "InstanceOwner"
          , candidateSource = source, candidateSourceSha256 = digest sourceBytes
          , candidateInterface = interfacePath, candidateInterfaceSha256 = digest interfaceBytes
          , candidateModuleVersion = replicate 64 '1'
          , candidateProductSha256 = replicate 64 '2'
          , candidateEvidenceSha256 = replicate 64 '3'
          , candidateImports = []
          , candidateGroups = [CandidateGroup 0 [] references]
          , candidatePackageImports = interfacePath ++ ".packages"
          , candidatePackageImportsSha256 = digest sidecar
          , candidateProductPath = interfacePath ++ ".product.cbor"
          , candidateExecutionSource = Nothing }
      encodeIn environment globals = do
        projected <- candidate globals
        encodeCertifiedProducts environment OrdinaryExecutionSource
          (Map.singleton (mkModuleName "InstanceOwner") iface)
          (emptyFinalizedModuleArtifacts environment) [projected] Nothing [] [] evidence "" ""
      encode = encodeIn producer
  withTiming $ do
    let repeated = replicate 1000 (global package Nothing)
          ++ [global (package { symbolOccurrence = "id" }) Nothing]
        certify = do
          started <- getMonotonicTimeNSec
          certified <- captureDiagnostics $ do
            bytes <- encode repeated >>= either fail pure
            _ <- evaluate (BS.length bytes)
            pure bytes
          finished <- getMonotonicTimeNSec
          putStrLn ("package certification requests=1001 wall_ms="
            ++ show ((finished - started) `div` 1000000))
          pure certified
    (first, firstLog) <- certify
    (second, secondLog) <- certify
    retainDiagnosticOracle "repeated-package-first" firstLog
    retainDiagnosticOracle "repeated-package-second" secondLog
    unless (first == second) $ fail "repeated package certification changed its wire evidence"
    retainByteOracle "repeated-package" first
    repeatedFacts <- certificateFacts first
    case codecCertificateModuleReferences repeatedFacts of
      [("main","InstanceOwner",[(0,references)])]
        | length references == 1001
        , length (codecCertificateOwners repeatedFacts) == 2
        , length (codecCertificateGlobalSeals repeatedFacts) == 2
        , null (codecCertificateTargets repeatedFacts) ->
            unless (sameRepeatedReferences references (codecCertificateOwners repeatedFacts)) $
              fail ("repeated package witnesses lost canonical deduplication or reference indices: "
                ++ show (take 3 references,drop 999 references,codecCertificateOwners repeatedFacts))
      _ -> fail "repeated package witnesses lost canonical deduplication or reference indices"
    forM_ [firstLog, secondLog] $ \diagnostics -> do
      unless (count "certified_package_global_requests" diagnostics == 1001
          && count "certified_package_global_resolutions" diagnostics == 2
          && count "certified_package_owner_loads" diagnostics == 1
          && count "certified_package_catalog_builds" diagnostics == 1
          && count "certified_package_owner_revalidations" diagnostics == 1) $
        fail "package certification rebuilt one owner for repeated or distinct symbols"
      let actual = count "certified_package_revalidation_bytes" diagnostics
          repeatedBytes = count "certified_package_reference_bytes" diagnostics
      unless (actual > 0 && repeatedBytes == 1001 * actual) $
        fail "package certification lost its counted duplicate-read evidence"
      putStrLn ("package certification requests=1001 owner_loads=1 final_reads=1"
        ++ " final_bytes=" ++ show actual ++ " former_final_bytes=" ++ show repeatedBytes)
    encode [global package Nothing, global (package { symbolOccurrence = "$missingSibling" }) Nothing] >>= \case
      Left _ -> pure ()
      Right _ -> fail "checked package interface authorized an absent sibling"
  verifyChangedPackageInterface producer package encodeIn global
  bytes <- encode [global package (Just 0), global home (Just 7)] >>= either fail pure
  retainByteOracle "mixed-retained" bytes
  retainedFacts <- certificateFacts bytes
  let owners = codecCertificateOwners retainedFacts
  unless (CodecRetainedOwner package 0 `elem` owners
      && CodecRetainedOwner home 7 `elem` owners
      && null (codecCertificatePackages retainedFacts)) $
    fail "retained values lost their exact generation or acquired package code demand"
  encode [global (package { symbolModule = "Missing.Package.Owner" }) Nothing] >>= \case
    Left _ -> pure ()
    Right _ -> fail "ordinary package owner without loaded interface evidence was accepted"
  let constructor = SymbolIdentity "ghc-internal" "GHC.Internal.Stack.Types" "value" "EmptyCallStack" Nothing
      synthetic = constructor { symbolOccurrence = "$internalSyntheticPackageSibling" }
      localProgram identities = (program [])
        { programConstructors = [ConstructorDecl
            (ConstructorIdentity (constructor { symbolNamespace = "constructor" })
              (TypeIdentity (constructor { symbolNamespace = "type", symbolOccurrence = "CallStack" }) (GhcAbi 0 0)))
            LiftedRefRep [] [] (CheckedLayout [] 8 0 []) 0 2 0]
        , programBindings = [NonRecursive (TopBinding identity
            (HeapBinding (ValueId (fromIntegral index)) (Constructor (ConstructorId 0) [])))
            | (index, identity) <- zip [0 :: Int ..] identities] }
      encodeProgram target = encodeCertifiedProducts producer OrdinaryExecutionSource Map.empty (emptyFinalizedModuleArtifacts producer) [] Nothing []
        [("target", target)] evidence "" ""
  let wired = preparedRootIdentity (dataConWorkId intDataCon)
      identities = [package, package { symbolOccurrence = "id" },
        package { symbolOccurrence = "fmap" }, constructor, wired]
  lookupStarted <- getMonotonicTimeNSec
  forM_ identities $ \identity -> do
    (identifier, _) <- resolvePackageGlobal producer identity >>= either fail pure
    _ <- evaluate (idName identifier)
    unless (preparedRootIdentity identifier == identity) $
      fail "package catalog selected a noncanonical defining Name"
  lookupFinished <- getMonotonicTimeNSec
  putStrLn ("standalone package lookups requests=5 wall_ms="
    ++ show ((lookupFinished - lookupStarted) `div` 1000000))
  let baseOwner = mkModule (stringToUnit "ghc-internal") (mkModuleName "GHC.Internal.Base")
      implicit = package { symbolOccurrence = "fmap" }
  (baseInterface, _) <- readPackageInterface producer baseOwner >>= either (fail . show) pure
  unless (any (\(_, declaration) -> mkVarOcc "fmap" `elem` ifaceDeclImplicitBndrs declaration)
      (mi_decls baseInterface)) $
    fail "package catalog fixture does not demand an implicit class binder"
  implicitName <- case Set.toList (Set.fromList
      [name | available <- mi_exports baseInterface, name <- availNames available
        , nameModule_maybe name == Just baseOwner, nameOccName name == mkVarOcc "fmap"]) of
    [name] -> pure name
    _ -> fail "implicit class binder lacks one canonical exported Name"
  forM_ [identities, reverse identities] $ \ordered -> do
    forM_ ordered $ \identity -> do
      (identifier, _) <- resolvePackageGlobal producer identity >>= either fail pure
      _ <- evaluate (idName identifier)
      when (identity == implicit) $ unless (idName identifier == implicitName) $
        fail "package catalog minted another Unique for an implicit class binder"
      when (identity == wired) $ unless (idName identifier == idName (dataConWorkId intDataCon)) $
        fail "package catalog lost the wired-in defining Name"
  withTiming $ do
    let repeatedImplicit = replicate 32 implicit
        ordered = identities ++ repeatedImplicit
    owners <- newOwnerInterfaceCache
    (batch, batchLog) <- captureDiagnostics
      (resolvePackageGlobals owners observationPackageSource producer ordered >>= either fail pure)
    unless (map preparedRootIdentity batch == ordered
        && count "prepared_recover_package_owner_loads" batchLog == 3
        && all ((== implicitName) . idName) (drop 5 batch)) $
      fail "recovery did not resolve ordered roots through one catalog per defining owner"
    unless (count "package_declaration.interface_read" batchLog == 3) $
      fail "fresh catalog control did not acquire all three defining interfaces"
    let modules = Set.toAscList (Set.fromList
          [mkModule (stringToUnit (T.unpack (symbolUnit ident)))
            (mkModuleName (T.unpack (symbolModule ident))) | ident <- identities])
    _ <- capturePreparedPackageInterfaces producer owners [(owner,Nothing) | owner <- modules]
      >>= either (fail . show) pure
    (cached, reuseLog) <- captureDiagnostics
      (resolvePackageGlobals owners observationPackageSource producer (reverse ordered) >>= either fail pure)
    unless (map idName cached == reverse (map idName batch)
        && count "package_declaration.catalog_reused" reuseLog == 3
        && count "package_declaration.interface_read" reuseLog == 0) $
      fail "held declaring contexts lost wired or implicit Names, or reopened a matched interface"
    resolvePackageGlobals owners observationPackageSource producer (ordered ++ [synthetic]) >>= \case
      Left _ -> pure ()
      Right _ -> fail "a prior successful owner lookup admitted an absent package binder"
    (forward, forwardLog) <- captureDiagnostics
      (encode (map (`global` Nothing) ordered) >>= either fail pure)
    (backward, backwardLog) <- captureDiagnostics
      (encode (map (`global` Nothing) (reverse ordered)) >>= either fail pure)
    retainDiagnosticOracle "implicit-forward" forwardLog
    retainDiagnosticOracle "implicit-backward" backwardLog
    forwardFacts <- certificateFacts forward
    backwardFacts <- certificateFacts backward
    restored <- case codecCertificateModuleReferences backwardFacts of
      [(unit,name,[(ordinal,references)])] | length references == 37 -> pure backwardFacts
        {codecCertificateModuleReferences=[(unit,name,[(ordinal,reverse references)])]}
      _ -> fail "package catalog fixture lacks its group reference inventory"
    unless (forwardFacts == restored) $
      fail "package lookup order changed canonical global seals, witnesses or reference order"
    forM_ [forwardLog, backwardLog] $ \diagnostics ->
      unless (count "certified_package_global_requests" diagnostics == 37
          && count "certified_package_global_resolutions" diagnostics == 5
          && count "certified_package_owner_loads" diagnostics == 3
          && count "certified_package_catalog_builds" diagnostics == 3
          && count "certified_package_owner_revalidations" diagnostics == 3) $
        fail "repeated implicit lookup escaped its certification-owned catalog capture"
  withTiming $ do
    (_, diagnostics) <- captureDiagnostics
      (encode (map (`global` Nothing) identities) >>= either fail pure)
    retainDiagnosticOracle "five-package-identities" diagnostics
    unless (count "certified_package_global_requests" diagnostics == 5
        && count "certified_package_global_resolutions" diagnostics == 5
        && count "certified_package_owner_loads" diagnostics == 3
        && count "certified_package_catalog_builds" diagnostics == 3
        && count "certified_package_owner_revalidations" diagnostics == 3) $
      fail "package catalog did not share ordinary, class, constructor and wired owner captures"
  forM_ [package { symbolModule = "GHC.Internal.Prelude" },
      package { symbolNamespace = "type" }] $ \identity -> do
    encode [global identity Nothing] >>= \case
      Left _ -> pure ()
      Right _ -> fail "package catalog admitted a reexport owner or another namespace"
    resolvePackageGlobal producer identity >>= \case
      Left _ -> pure ()
      Right _ -> fail "standalone package lookup admitted a reexport owner or another namespace"
  localBytes <- encodeProgram (localProgram [constructor, synthetic]) >>= either fail pure
  retainByteOracle "local-package" localBytes
  local <- certificateFacts localBytes
  unless (case codecCertificatePackages local of
      [("ghc-internal","GHC.Internal.Stack.Types",_,sha)] -> length sha == 64
      _ -> False) $
    fail "local package constructor without incoming globals lacks exact interface evidence"
  unless (null (codecCertificateOwners local)) $
    fail "local package constructor added an incoming global witness"
  internal <- encodeProgram (localProgram [synthetic]) >>= either fail certificateFacts
  unless (null (codecCertificatePackages internal) && null (codecCertificateOwners internal)) $
    fail "noncanonical internal package helper supplied external interface authority"
  encodeProgram ((localProgram [constructor, synthetic])
    { programGlobals = [global synthetic Nothing] }) >>= \case
      Left _ -> pure ()
      Right _ -> fail "witnessed package module authorized a noncanonical package sibling"
  putStrLn "local package exports: canonical constructor without globals, internal helper and synthetic demand refusal passed"
  putStrLn "package and retained witnesses: ordinary package checks, exact map/gen0 and home/gen7 passed"

  where
    count :: String -> String -> Integer
    count = counterTotal
    retainByteOracle label bytes =
      lookupEnv "TIDEPOOL_CERTIFICATE_BYTE_ORACLE" >>= mapM_ (\prefix ->
        BS.writeFile (prefix ++ "-" ++ label ++ ".cbor") bytes)
    retainDiagnosticOracle label diagnostics =
      lookupEnv "TIDEPOOL_CERTIFICATE_BYTE_ORACLE" >>= mapM_ (\prefix ->
        writeFile (prefix ++ "-" ++ label ++ ".log") diagnostics)
    sameRepeatedReferences references owners = case references of
      firstIndex:rest | length owners == 2 -> all (== firstIndex) (take 999 rest)
        && case drop 999 rest of
          [secondIndex] -> secondIndex /= firstIndex
            && occurrenceAt firstIndex owners == Just "map"
            && occurrenceAt secondIndex owners == Just "id"
          _ -> False
      _ -> False
    occurrenceAt index owners
      | index >= 0 && index < length owners = Just (symbolOccurrence (case owners !! index of
          CodecSourceOwner _ _ _ _ binder -> binder
          CodecRetainedOwner binder _ -> binder
          CodecPackageOwner _ _ _ binder -> binder))
      | otherwise = Nothing

-- Immutable capture survives origin drift. A new resolution or capture must
-- authenticate the current origin again before it can issue another selection.
verifyChangedPackageInterface :: HscEnv -> SymbolIdentity
  -> (HscEnv -> [GlobalDecl] -> IO (Either String BS.ByteString))
  -> (SymbolIdentity -> Maybe Word64 -> GlobalDecl) -> IO ()
verifyChangedPackageInterface producer identity encodeIn global = withScratch $ \work -> do
  let owner = mkModule (stringToUnit (T.unpack (symbolUnit identity)))
        (mkModuleName (T.unpack (symbolModule identity)))
      path = work </> "mutable-package.hi"
  (_, location) <- readPackageInterface producer owner >>= either (fail . show) pure
  original <- BS.readFile (ml_hi_file location)
  BS.writeFile path original
  finder <- initFinderCache
  addModuleToFinder finder (GWIB owner NotBoot) (location { ml_hi_file = path })
  let environment = producer { hsc_FC = finder }
      encode = encodeIn environment [global identity Nothing, global identity Nothing]
      witness root = (T.pack (packageUnit root), T.pack (packageModule root),
        packagePath root, T.pack (packageSha256 root))
      capture output known root = captureSelectedPackageWitnesses observationPackageSource mempty (work </> output) known [witness root]
      requireBytes (captured,writes) = do
        [(unit,name,owned,seal)] <- pure captured
        copied <- BS.readFile owned
        unless (copied == original && seal == T.pack (digest original)
            && freshOutputSealFacts writes == [(owned,(SHA.hash original,Nothing))])
          (fail "package capture lost its actual issued interface bytes or seal")
        pure (unit,name,owned)
  first <- encode >>= either fail pure
  (firstId, firstRoot) <- resolvePackageGlobal environment identity >>= either fail pure
  owners <- newOwnerInterfaceCache
  tokens <- capturePreparedPackageInterfaces environment owners [(owner,Nothing)] >>= either (fail . show) pure
  let names = hsc_NC environment
      catalog env = lookupOwnerPackageCatalog env owners owner path (packageSha256 firstRoot)
  alternate <- readMVar (nsNames names) >>= newMVar
  same <- catalog environment
  different <- catalog (environment { hsc_NC = names { nsNames = alternate } })
  rerouted <- lookupOwnerPackageCatalog environment owners owner (ml_hi_file location) (packageSha256 firstRoot)
  unless (isJust same && isNothing different && isNothing rerouted)
    (fail "package catalog did not preserve its exact issuing NameCache and selected route")
  (unit,name,owned) <- capture "first" Map.empty firstRoot >>= either fail requireBytes
  Just token <- pure (Map.lookup owner tokens)
  let captured = Map.singleton (unit,name) (owned,token)
  (do
      BS.writeFile path "invalid interface"
      _ <- capture "held-after-drift" captured firstRoot >>= either fail requireBytes
      capture "fresh-after-drift" Map.empty firstRoot >>= \case
        Left _ -> pure ()
        Right _ -> fail "fresh capture accepted changed origin bytes"
      encode >>= \case
        Left _ -> pure ()
        Right _ -> fail "fresh structural certification reused an owner after origin drift"
      resolvePackageGlobals owners observationPackageSource environment [identity,identity] >>= \case
        Left _ -> pure ()
        Right _ -> fail "fresh recovery batch reused a changed interface"
      resolvePackageGlobal environment identity >>= \case
        Left _ -> pure ()
        Right _ -> fail "fresh package lookup reused a changed interface")
    `finally` BS.writeFile path original
  restored <- encode >>= either fail pure
  unless (restored == first) $ fail "restored package interface did not recover fresh certification"
  (restoredId, restoredRoot) <- resolvePackageGlobal environment identity >>= either fail pure
  _ <- capture "fresh-restored" Map.empty restoredRoot >>= either fail requireBytes
  unless (idName restoredId == idName firstId) $
    fail "restored package lookup changed its canonical Name"
  putStrLn "package custody: held bytes survive drift; fresh issuance refuses and restored origin recovers"

resolutionSearchOrderHistory :: IO ()
resolutionSearchOrderHistory = withScratch $ \work -> do
  let catalog = work </> "catalog"
      captured = work </> "captured"
      selectedPath root = root </> "SearchSelected.hs"
      target = work </> "SearchRequest.hs"
      verify compile first second = do
        prepared <- compile (PreparedProducts Nothing) Set.empty GeneralCompile
          Nothing target [first, second, work] Nothing
        let evidence = preparedFreshDependencies prepared
        row <- case [row | row <- dependencyResolutions evidence
          , dependencyResolutionModule row == "SearchSelected"
          , dependencyResolutionQualifier row == DependencyUnqualified
          , not (dependencyResolutionBoot row)] of
          [row] -> pure row
          _ -> fail "request search history omitted one selected home import"
        negative <- case reverse (dependencyResolutionCandidates row) of
          chosen : rest | chosen == selectedPath first -> pure (reverse rest)
          _ -> fail "request search history omitted its selected-source cutoff"
        unless (dependencyResolutionSelected row == Just (selectedPath first)
            && selectedPath second `notElem` dependencyResolutionCandidates row) $
          fail "request search history borrowed another summary's search order"
        absent <- and <$> mapM (fmap not . doesFileExist) negative
        unless absent $ fail "request search history issued an existing negative candidate"
        validateDependencyEvidence evidence
  mapM_ createDirectory [catalog, captured]
  forM_ [catalog, captured] $ \root -> writeFile (selectedPath root)
    "module SearchSelected where\nselected :: Int\nselected = 41\n"
  writeFile (catalog </> "SearchStable.hs")
    "module SearchStable where\nstable :: Int\nstable = 1\n"
  writeFile target (unlines ["module SearchRequest where", "import SearchStable"
    , "import SearchSelected", "__result :: Int", "__result = stable + selected"])
  withResidentPipelineSelected [] $ \compile -> do
    verify compile catalog captured
    verify compile captured catalog
    verify compile catalog captured

dependencyCandidateOrder :: IO ()
dependencyCandidateOrder = withScratch $ \work -> withCurrentDirectory work $ do
  let spellings = [".", work, "./", "first/./", "first", "first/../second", "/", "λ\"\\\n\t"]
      modules = ["A", "A.B.C", "Mü.Page'", "", ".A", "A..B", "A.", "/Abs", "A//Q", "Q.λ\"\\\r\SOH"]
  forM_ [[], spellings, reverse spellings] $ \paths -> do
    search <- captureDependencySearchPath paths
    absolute <- mapM makeAbsolute paths
    forM_ modules $ \name -> forM_ [False, True] $ \boot -> do
      let relative = map (\c -> if c == '.' then '/' else c) name
          extensions = if boot then [".hs-boot", ".lhs-boot"] else [".hs", ".lhs", ".hsig", ".lhsig"]
          allPaths = nub [normalise (root </> relative ++ ext) | root <- absolute, ext <- extensions]
          choices = Nothing : map Just (allPaths ++ [work </> "outside-search-path"])
      forM_ choices $ \selected -> do
        let expected = case selected of
              Nothing -> allPaths
              Just path -> takeWhile (/= path) allPaths ++ [path]
            row = DependencyResolution DependencyUnqualified name boot selected
            factored = row (dependencyCandidates search name boot selected)
            literal = row (map LiteralCandidate expected)
            actual = dependencyResolutionCandidates factored
            encode entry = encodeDependencyEvidence (DependencyEvidence False False [] [entry] [] [])
        unless (actual == expected && factored == literal && literal == factored) $
          fail ("dependency candidates differ for " ++ show (paths, name, boot, selected, actual, expected))
        unless (encode factored == encode literal) $
          fail ("factored dependency JSON differs for " ++ show (paths, name, boot, selected))

-- Exercise the same selection through repeated admission and publication
-- checks. The ordinary and boot searches must stop at their own chosen file.
dependencyCandidateFreshness :: IO ()
dependencyCandidateFreshness = withScratch $ \work -> do
  let first = work </> "first-λ"
      second = work </> "second"
      later = work </> "later"
      blocked = work </> "plain-file"
      roots = [blocked,first,second,later]
      owner = "Nested.Mü"
      file root ext = root </> "Nested" </> "Mü" ++ ext
  writeFile blocked "not a directory"
  forM_ [first,second,later] $ \root -> createDirectoryIfMissing True (root </> "Nested")
  search <- captureDependencySearchPath roots
  nested <- captureDependencySearchPath [root </> "Nested" | root <- roots]
  forM_ [False,True] $ \boot -> do
    let suffix = if boot then "-boot" else ""
        earlier = file first (".hs" ++ suffix)
        chosen = file second (".lhs" ++ suffix)
        laterPath = file later (".hs" ++ suffix)
        paths = dependencyCandidates search owner boot Nothing
        resolution = DependencyResolution DependencyUnqualified owner boot (Just chosen)
        full = resolution paths
        truncated = resolution (dependencyCandidates search owner boot (Just chosen))
        literal = resolution (map LiteralCandidate (dependencyResolutionCandidates full))
    unless (paths == dependencyCandidates nested "Mü" boot Nothing)
      (fail "candidate equality depends on where the root suffix is split")
    writeFile chosen "selected"
    source <- sourceEvidence chosen
    let selection row = SourceSelectedOriginals [] (DependencyEvidence True True [source] [row] [] [])
        check expected = forM_ [full,truncated,literal] $ \row -> do
          actual <- revalidateSourceSelectedOriginals (selection row)
          unless (actual == expected) (fail ("source freshness disagrees with physical lookup, boot=" ++ show boot))
        checkError path missing = forM_ [full,truncated,literal] $ \row -> do
          actual <- try (revalidateSourceSelectedOriginals (selection row)) :: IO (Either IOException Bool)
          case actual of
            Left err | isDoesNotExistError err == missing && ioeGetFileName err == Just path -> pure ()
            _ -> fail ("source lookup error lost the actual path: " ++ show (path,actual))
    createFileLink laterPath laterPath
    check True
    removeFile laterPath
    package <- revalidateSourceSelectedOriginals (selection (full {dependencyResolutionSelected=Nothing}))
    when package (fail "a package import skipped a newly present home candidate")
    createDirectory earlier
    check True
    removeDirectoryRecursive earlier
    createFileLink chosen earlier
    check False
    removeFile earlier
    check True
    createFileLink earlier earlier
    checkError earlier False
    removeFile earlier
    writeFile chosen "modified"
    check False
    removeFile chosen
    checkError chosen True
    writeFile chosen "selected"
    check True

-- File-backed Val transport compares the sidecar with the names in the
-- rehydrated GHC binder type. Original rows are unnecessary for this receipt.
wideValueRequirements :: IO ()
wideValueRequirements = withScratch $ \work -> do
  let names = ["NominalOwner" ++ show i | i <- [1 .. 129 :: Int]]
      target = work </> "WideValue.hs"
      owner = SessionModule ValMod (Generation 1)
      sidecar = sessionHiPath work owner ++ ".requirements"
  forM_ names $ \name -> writeFile (work </> name ++ ".hs")
    ("module " ++ name ++ " where\ndata Token = Token\n")
  writeFile target $ unlines $
    ["module WideValue where"] ++ ["import qualified " ++ name | name <- names]
    ++ ["__result :: IO (" ++ intercalate " -> " (map (++ ".Token") names ++ ["()"]) ++ ")"
       , "__result = pure (error \"unused wide fixture\")"]
  prepared <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty CertifyHomeProductsCompile
    Nothing target [work] Nothing
  let result = pprPipelineResult prepared
      environment = prHscEnv result
  _ <- mkBoundBinders ["captured"] 1 work result
  originals <- newPreparedOriginalInterfaceArtifacts prepared work
  expected <- forM (sort names) $ \name -> do
    bytes <- originalInterfaceBytes originals (mkModule (stringToUnit "main") (mkModuleName name))
      >>= maybe (fail ("missing issued interface for " ++ name)) pure
    pure (TList [TString (T.pack "main"), TString (T.pack name), TString (T.pack (digest bytes))])
  let capture = do
        (hydrated, _, snapshot) <- injectSessionIfaceWithBindings work owner environment
        inputs <- newOriginalInterfaceArtifactsWithSessionCaptures hydrated (pprFinalizedModules prepared)
          [] [snapshot] work
        held <- captureFinalizedModuleArtifacts inputs hydrated Map.empty Map.empty
          (DependencyEvidence False False [] [] [] []) work
        pure (toStrictByteString (encodeFinalizedModuleArtifacts held))
      refuse bytes = do
        BS.writeFile sidecar bytes
        outcome <- try (void capture) :: IO (Either IOException ())
        case outcome of
          Left err | isUserError err
            && ioeGetErrorString err == "captured value requirements differ from its decoded binding types" -> pure ()
          _ -> fail "malformed requirements did not reach the value-owner refusal"
      encodeRows = toStrictByteString . encodeTerm . TList
  issued <- BS.readFile sidecar
  rows <- case deserialiseFromBytes decodeTerm (BSL.fromStrict issued) of
    Right (rest,TList entries) | BSL.null rest && length entries == length names -> pure entries
    _ -> fail "session binder writer omitted the wide nominal requirements"
  sealed <- capture
  case deserialiseFromBytes decodeTerm (BSL.fromStrict sealed) of
    Right (rest,TList [TString version,TList [TString home],TList [],TList [TList value]])
      | BSL.null rest, version == T.pack "tidepool-ghc-finalized-module-v2", home == T.pack "main"
      , [TString unit,TString name,_,_,_,_,_,_,TList requirements] <- value
      , unit == home, name == T.pack (moduleNameString (renderSessionModule owner))
      , requirements == expected -> pure ()
    _ -> fail "value capture lost its nominal owners or their issued interface seals"
  BS.writeFile sidecar (encodeRows (reverse rows))
  reordered <- capture
  unless (reordered == sealed) (fail "sidecar enumeration changed the value receipt")
  case rows of
    (x:_:rest) -> do
      refuse (encodeRows (x:x:rest))
      refuse (encodeRows (x:TList [TString (T.pack "main"),TString (T.pack "WideValue")]:rest))
    _ -> fail "wide value control needs distinct nominal owners"
  refuse (BS.pack [0x9a,0xff,0xff,0xff,0xff])
  refuse (BS.snoc issued 0)
  BS.writeFile sidecar issued
  restored <- capture
  unless (restored == sealed) (fail "restored value requirements changed the receipt")

resolutionPaths :: IO ()
resolutionPaths = do
  original <- getCurrentDirectory
  let fixtureRoot = original </> "test-source-boot" </> "fixtures"
  withScratch $ \work -> withCurrentDirectory work $ do
    forM_ ["InstanceOwner", "InstanceRelay", "InstanceConsumer"] $ \name ->
      copyFile (fixtureRoot </> name ++ ".hs") (work </> name ++ ".hs")
    createDirectory (work </> "padding")
    createDirectory (work </> "later")
    cwd <- getCurrentDirectory
    let parentRoot = "padding" </> ".."
        roots = [parentRoot, ".", work, "later", parentRoot]
        target = work </> "InstanceConsumer.hs"
        extensions = [".hs", ".lhs", ".hsig", ".lhsig"]
        expectedNegative =
          [normalise (root </> "Prelude" ++ extension)
          | root <- [cwd, cwd </> parentRoot, cwd </> "later"], extension <- extensions]
        resolution name evidence = case
          [row | row <- dependencyResolutions evidence
            , dependencyResolutionQualifier row == DependencyUnqualified
            , dependencyResolutionModule row == name, not (dependencyResolutionBoot row)] of
          [row] -> pure row
          _ -> fail ("resolution path fixture lacks one import: " ++ name)
        resolutionBytes evidence = encodeDependencyEvidence (evidence
          {dependencySources = [], dependencyModules = [], dependencyPackages = []})
        verify evidence = do
          package <- resolution "Prelude" evidence
          unless (isNothing (dependencyResolutionSelected package)
              && dependencyResolutionCandidates package == expectedNegative) $
            fail "root aliases changed ordered negative package candidates or collapsed parent segments"
          home <- resolution "InstanceRelay" evidence
          let chosen = normalise (cwd </> "InstanceRelay.hs")
          unless (dependencyResolutionSelected home == Just chosen
              && dependencyResolutionCandidates home == [chosen]) $
            fail "selected source cutoff retained a lower root or another extension"
    cold <- runPipelineSelected (PreparedProducts Nothing) target roots
    verify (preparedFreshDependencies cold)
    coldFixture <- capturePreparedFixture work cold
    writeManifestFor ["InstanceOwner"] work coldFixture
    withResidentPipelineSelected roots $ \compile -> do
      let reuse = compile (PreparedProducts (Just (manifest work))) Set.empty GeneralCompile
            Nothing target [] Nothing
      warm <- reuse
      verify (preparedFreshDependencies warm)
      unless (resolutionBytes (preparedFreshDependencies warm) == resolutionBytes (preparedFreshDependencies cold)) $
        fail "warm reuse changed serialized ordered resolution evidence"
      unless (Set.fromList (map candidateModule (pprAcceptedCandidates warm))
          == Set.fromList ["InstanceOwner"]) $
        fail "root alias fixture failed to admit its unchanged candidate owners"
      let source = work </> "Prelude.hs"
      (do writeFile source (unlines ["{-# LANGUAGE PackageImports #-}"
            , "module Prelude (module PackagePrelude) where"
            , "import \"base\" Prelude as PackagePrelude"])
          reuse >>= requireRefused "new home selection with root aliases")
        `finally` removeFile source
      restored <- reuse
      verify (preparedFreshDependencies restored)
      unless (resolutionBytes (preparedFreshDependencies restored) == resolutionBytes (preparedFreshDependencies cold)) $
        fail "restored selection changed serialized ordered resolution evidence"
      unless (length (pprAcceptedCandidates restored) == 1) $
        fail "restored negative root evidence did not recover unchanged owners"
    putStrLn "resolution-paths scenarios=4: cold/warm ordered aliases and parent roots, new home shadow refusal, restored selection passed"

-- The fixed two-module SOURCE SCC is surrounded by ordinary candidate
-- products. A separate case makes Independent1 a real ordinary+boot input;
-- it must stay in GHC's fresh-load closure while the other members stay out.
mixedGraph :: Bool -> Int -> IO ()
mixedGraph required count = withScratch $ \work -> do
  forM_ ["CacheEven.hs", "CacheEven.hs-boot", "CacheOdd.hs", "CacheEntry.hs"] $ \file ->
    copyFile ("test-source-boot/fixtures" </> file) (work </> file)
  let independent = ["Independent" ++ show index | index <- [1 .. count]]
      expected = ["CacheEven", "CacheOdd"] ++ independent
  forM_ independent $ \name -> writeFile (work </> name ++ ".hs") (unlines
    ["module " ++ name ++ " where", "data Token = Token", "value :: Int", "value = 1"])
  entry <- BSC.unpack <$> BS.readFile (work </> "CacheEntry.hs")
  writeFile (work </> "CacheEntry.hs") (unlines
    (take 4 (lines entry) ++ ["import qualified " ++ name | name <- independent]
      ++ drop 4 (lines entry)) ++ "\nindependentTotal :: Int\nindependentTotal = "
      ++ foldr1 (\left right -> left ++ " + " ++ right) [name ++ ".value" | name <- independent] ++ "\n")
  if required
    then forM_ ["CacheEven.hs", "CacheEven.hs-boot"] $ \file -> do
      content <- BSC.unpack <$> BS.readFile (work </> file)
      let body = unlines (take 3 (lines content) ++ ["import qualified Independent1"] ++ drop 3 (lines content))
          anchor = "\nanchor :: Independent1.Token\n"
            ++ if file == "CacheEven.hs" then "anchor = Independent1.Token\n" else ""
      writeFile (work </> file) (body ++ anchor)
    else pure ()
  cold <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty GeneralCompile Nothing
    (work </> "CacheEntry.hs") [work] (Just (work </> "build-products"))
  unless (Set.fromList (preparedNames cold) == Set.fromList ("CacheEntry" : expected)) $
    fail "mixed SOURCE producer omitted an original module"
  coldFixture <- capturePreparedFixture work cold
  writeGenuineCandidateManifestFor expected work coldFixture
  withResidentPipelineSelected [work] $ \compile ->
    forM_ [1 .. 3 :: Int] $ \sample -> do
      hPutStrLn stderr ("mixed-source-start independent=" ++ show count
        ++ " required=" ++ show required ++ " sample=" ++ show sample)
      start <- getMonotonicTimeNSec
      result <- compile (PreparedProducts (Just (manifest work))) Set.empty GeneralCompile
        Nothing (work </> "CacheEntry.hs") [] Nothing
      end <- getMonotonicTimeNSec
      requireMixed count result
      let evidence = preparedFreshDependencies result
          negative = length [resolution | resolution <- dependencyResolutions evidence
            , dependencyResolutionSelected resolution == Nothing
            , not (null (dependencyResolutionCandidates resolution))]
      unless (negative > 0) (fail "mixed reuse omitted negative home lookup witnesses")
      hPutStrLn stderr ("mixed-source-result independent=" ++ show count
        ++ " required=" ++ show required ++ " sample=" ++ show sample
        ++ " elapsed_ns=" ++ show (end - start)
        ++ " accepted=" ++ show (length (pprAcceptedCandidates result))
        ++ " extracted=" ++ show (length (pprModules result))
        ++ " negative_lookups=" ++ show negative)
    -- Refusals run on the smallest mixed graph and are outside measurement.
  if count == 1 then do
    exerciseRefusalsWith (\_ -> requireMixed count) work (reuseFresh work)
    exerciseFamilyRefusal work
    exerciseIndependentDrift work
    exerciseNegativeHomeSelection work
    else pure ()
  executable <- lookupEnv "TIDEPOOL_TEST_SOURCE_BOOT_CHILD" >>= maybe
    (fail "missing declared source-boot child executable") pure
  (exit, _, errors) <- readProcessWithExitCode executable ["--mixed-fresh", work, show count] ""
  unless (exit == ExitSuccess) $ fail ("fresh mixed worker failed: " ++ errors)
  let expectedLoad = if required then 3 else 2 :: Int
      loadCounts = counterValues "home_products_source_load_owners" errors
  unless (loadCounts == [fromIntegral expectedLoad]) $
    fail ("fresh mixed worker loaded unrelated owners: " ++ show loadCounts)
  putStrLn ("mixed SOURCE: PASS independent=" ++ show count ++ " required=" ++ show required)

requireMixed :: Int -> PreparedPipelineResult -> IO ()
requireMixed count result = unless
  (Set.fromList (map candidateModule (pprAcceptedCandidates result)) == Set.fromList
      (["CacheEven", "CacheOdd"] ++ ["Independent" ++ show index | index <- [1 .. count]])
    && preparedNames result == ["CacheEntry"]
    && dependencyCacheSafe (preparedFreshDependencies result)
    && dependencySelectionComplete (preparedFreshDependencies result)) $
  fail ("mixed SOURCE reuse changed closure: accepted="
    ++ show (map candidateModule (pprAcceptedCandidates result))
    ++ " prepared=" ++ show (preparedNames result))

-- Only GHC source failures, including dependency-loader diagnostics, can
-- satisfy a failed compile. A completed compile must reject all candidates.
requireBootRefusal :: String -> IO PreparedPipelineResult -> IO ()
requireBootRefusal label action = sourceFailureDiagnostics action >>= \case
  Left diagnostics
    | any (\diagnostic -> dSeverity diagnostic == DiagError && not (null (dMessage diagnostic))) diagnostics -> pure ()
    | otherwise -> fail (label ++ " failed without a source error diagnostic: " ++ show diagnostics)
  Right result -> requireRefused label result

bootRefusalFailureIsolation :: IO ()
bootRefusalFailureIsolation = do
  let marker = "injected unrelated boot fixture IO failure"
      refuse = requireBootRefusal "injected boot refusal"
  ioFailure <- try (refuse (throwIO (userError marker))) :: IO (Either IOException ())
  unless (case ioFailure of
      Left exception -> isUserError exception && ioeGetErrorString exception == marker
      Right _ -> False) (fail "boot refusal accepted or replaced an unrelated IO failure")
  cancelled <- try (refuse (throwIO ThreadKilled)) :: IO (Either AsyncException ())
  unless (case cancelled of Left ThreadKilled -> True; _ -> False)
    (fail "boot refusal accepted or replaced asynchronous cancellation")
  workerFailure <- try (refuse (throwIO DependencyWorkerFailure)) :: IO (Either DependencyLoadFailure ())
  unless (case workerFailure of Left DependencyWorkerFailure -> True; _ -> False)
    (fail "boot refusal accepted or replaced a dependency worker failure")

exerciseFamilyRefusal :: FilePath -> IO ()
exerciseFamilyRefusal work = do
  let boot = work </> "CacheEven.hs-boot"
  original <- BS.readFile boot
  -- The same nominal family has a different kind in the current boot input.
  (do writeFile boot (unlines [if line == "type family Payload a"
        then "type family Payload a b" else line | line <- lines (BSC.unpack original)])
      requireBootRefusal "changed boot family arity" (reuseFresh work))
    `finally` BS.writeFile boot original
  reuseFresh work >>= requireMixed 1

exerciseIndependentDrift :: FilePath -> IO ()
exerciseIndependentDrift work = do
  let source = work </> "Independent1.hs"
  original <- BS.readFile source
  (do writeFile source (unlines [if line == "value = 1"
        then "value = 2" else line | line <- lines (BSC.unpack original)])
      result <- reuseFresh work
      unless (Set.fromList (map candidateModule (pprAcceptedCandidates result))
          == Set.fromList ["CacheEven", "CacheOdd"]
        && Set.fromList (preparedNames result) == Set.fromList ["Independent1", "CacheEntry"]
        && dependencyCacheSafe (preparedFreshDependencies result)
        && dependencySelectionComplete (preparedFreshDependencies result)) $
        fail "unrelated source drift skipped a changed product or lost the SOURCE SCC")
    `finally` BS.writeFile source original
  reuseFresh work >>= requireMixed 1

exerciseNegativeHomeSelection :: FilePath -> IO ()
exerciseNegativeHomeSelection work = do
  let source = work </> "Prelude.hs"
  -- This was an absent home path in every producer's package-import witness.
  -- Its current presence changes GHC's selection even though it reexports
  -- the same package Names. No original candidate can skip that new owner.
  (do writeFile source (unlines ["{-# LANGUAGE PackageImports #-}"
        , "module Prelude (module PackagePrelude) where"
        , "import \"base\" Prelude as PackagePrelude"])
      result <- reuseFresh work
      requireRefused "new home Prelude selection" result)
    `finally` removeFile source
  reuseFresh work >>= requireMixed 1

exerciseRefusals :: FilePath -> IO PreparedPipelineResult -> IO ()
exerciseRefusals = exerciseRefusalsWith requireReused

exerciseRefusalsWith
  :: (String -> PreparedPipelineResult -> IO ()) -> FilePath -> IO PreparedPipelineResult -> IO ()
exerciseRefusalsWith requireAccepted work reuse = do
  -- The type ABI changes while the ordinary source bytes and interfaces
  -- remain unchanged. Fresh boot validation must refuse the old SCC.
  let boot = work </> "CacheEven.hs-boot"
  original <- BS.readFile boot
  (do writeFile boot (unlines [if line == "even' :: Int -> Parity"
        then "even' :: Bool -> Bool" else line | line <- lines (BSC.unpack original)])
      requireBootRefusal "changed boot ABI" reuse)
    `finally` BS.writeFile boot original
  reuse >>= requireAccepted "resident reuse after ABI refusal"
  -- CPP has readable inputs outside the bounded source graph. Refuse the
  -- entire SCC even when this particular source happens to typecheck.
  (BS.writeFile boot ("{-# LANGUAGE CPP #-}\n" <> original) >>
    reuse >>= requireRefused "untracked boot CPP")
    `finally` BS.writeFile boot original
  reuse >>= requireAccepted "resident reuse after refusal"


reuseFresh :: FilePath -> IO PreparedPipelineResult
reuseFresh work = runPipelineSelected (PreparedProducts (Just (manifest work)))
  (work </> "CacheEntry.hs") [work]

requireReused :: String -> PreparedPipelineResult -> IO ()
requireReused label result = do
  let work = pprPhasePreparationWork result
  unless (passiveCandidateObservations work == 2 && passivePhasePreparations work == 0
      && checkedPhasePreparations work > 0)
    (fail (label ++ " replayed passive candidate phase preparation: " ++ show work))
  unless
   (Set.fromList (map candidateModule (pprAcceptedCandidates result))
      == Set.fromList ["CacheEven", "CacheOdd"]
    && all (`notElem` preparedNames result) ["CacheEven", "CacheOdd"]
    && "CacheEntry" `elem` preparedNames result
    && dependencyCacheSafe (preparedFreshDependencies result)
    && dependencySelectionComplete (preparedFreshDependencies result)) $
   fail (label ++ " did not reuse exact SOURCE SCC: accepted="
    ++ show (map candidateModule (pprAcceptedCandidates result))
    ++ " prepared=" ++ show (preparedNames result))

requireRefused :: String -> PreparedPipelineResult -> IO ()
requireRefused label result = unless (null (pprAcceptedCandidates result)) $
  fail (label ++ " retained a stale SOURCE SCC")

verifyHydration :: FilePath -> PreparedPipelineResult -> IO ()
verifyHydration work cold = do
  let producer = prHscEnv (pprPipelineResult cold)
      names = map mkModuleName ["CacheEven", "CacheOdd"]
      graph = hsc_mod_graph producer
      ordinary = [summary | ModuleNode _ summary <- mgModSummaries' graph
        , ms_hsc_src summary == HsSrcFile, ms_mod_name summary `elem` names]
      boots = [summary | ModuleNode _ summary <- mgModSummaries' graph
        , ms_hsc_src summary == HsBootFile, ms_mod_name summary `elem` names]
  candidates <- readModuleCandidates (manifest work) >>= either fail pure
  interfaces <- forM ["CacheEven", "CacheOdd"] $ \name -> do
    candidate <- case [value | value <- candidates, candidateModule value == name] of
      [value] -> pure value
      _ -> fail "SOURCE hydration lost its genuine candidate interface"
    iface <- maybe (fail "missing original source iface") pure
      (Map.lookup (mkModuleName name) (pprProductInterfaces cold))
    pure (ExactIfaceArtifact (candidateUnit candidate) name (candidateInterface candidate)
      (candidateInterfaceSha256 candidate) (candidateInterfaceRequirements candidate), iface)
  libdir <- getLibdir
  runGhc (Just libdir) $ do
    fresh <- liftIO (freshExactContext producer)
    let current = fresh {hsc_mod_graph = graph}
    setSession current
    restored <- hydrateCandidateHomeProducts current graph interfaces ordinary boots
    case restored of
      Left reason -> liftIO (fail ("fresh SOURCE hydration refused: " ++ reason))
      Right _ -> pure ()

-- Lazily checked declarations can outlive the request that read the interface.
-- Probe each private hook and the unforced diagnostic origin separately.
-- They must already be dead before another scope demands these definitions.
{-# NOINLINE importFromPrivateScope #-}
importFromPrivateScope
  :: HscEnv -> IO (Module, [(String,Weak (IORef Int))], Weak TmpFs, IORef Int)
importFromPrivateScope lane = do
  logToken <- newIORef (0 :: Int)
  phaseToken <- newIORef (0 :: Int)
  finderToken <- newIORef (0 :: Int)
  originToken <- newIORef (0 :: Int)
  calls <- newIORef (0 :: Int)
  tmp <- initTmpFs >>= evaluate
  weakMarker <- forM [("logger",logToken),("phases",phaseToken),("finder",finderToken),("origin",originToken)] $
    \(label,token) -> do
      witness <- mkWeakIORef token (pure ())
      pure (label,witness)
  weakTmp <- mkWeakPtr tmp Nothing
  let touched marker = atomicModifyIORef' marker (\n -> (n+1,())) >>
        atomicModifyIORef' calls (\n -> (n+1,()))
      traced = hscUpdateFlags
        (\flags -> gopt_set (dopt_set flags Opt_D_dump_if_trace) Opt_IgnoreInterfacePragmas) lane
      private = traced
        { hsc_logger = pushLogHook (\_ _ _ _ _ -> touched logToken) (hsc_logger traced)
        , hsc_hooks = (hsc_hooks traced)
            { runPhaseHook = Just (PhaseHook (\_ -> touched phaseToken >> fail "unexpected compiler phase")) }
        , hsc_tmpfs = tmp
        , hsc_FC = (hsc_FC traced)
            { lookupFinderCache = \key -> touched finderToken >> lookupFinderCache (hsc_FC traced) key } }
      origin = if originToken == calls then text "unused" else text "request origin"
  found <- findImportedModule private (mkModuleName "Data.Text") NoPkgQual
  owner <- case found of
    Found _ m -> evaluate m
    _ -> fail "Data.Text is missing from the compiler package closure"
  before <- hscEPS lane
  when (isJust (lookupModuleEnv (eps_PIT before) owner)) $
    fail "Data.Text already loaded before the first importer"
  loaded <- initIfaceCheck origin private
    (loadInterface (text "private importer") owner ImportBySystem)
  case loaded of
    MaybeErr.Succeeded iface | mi_module iface == owner -> pure ()
    _ -> fail "Data.Text interface load failed"
  observed <- readIORef calls
  when (observed == 0) (fail "private importer hooks were never active")
  writeIORef calls 0
  pure (owner,weakMarker,weakTmp,calls)

sharedLazyPackageLifetime :: IO ()
sharedLazyPackageLifetime =
  withResidentCompilerScopes [] $ \runScope -> do
    (owner,marker,tmp,calls) <- runScope (pure ()) $ \scope ->
      scopedRunGhc scope getSession >>= importFromPrivateScope
    performMajorGC >> performMajorGC
    hooksLive <- fmap catMaybes $ forM marker $ \(label,witness) -> do
      live <- deRefWeak witness
      pure (label <$ live)
    tmpLive <- isJust <$> deRefWeak tmp
    runScope (pure ()) $ \scope -> do
      lane <- scopedRunGhc scope getSession
      before <- hscEPS lane
      iface <- maybe (fail "lost shared package interface after END") pure
        (lookupModuleEnv (eps_PIT before) owner)
      let ids = [i | exported <- mi_exports iface, name <- availNames exported
                   , Just (AnId i) <- [lookupTypeEnv (eps_PTE before) name]]
      unfoldings <- evaluate (length [() | i <- ids, isJust (maybeUnfoldingTemplate (realIdUnfolding i))])
      after <- hscEPS lane
      lateCalls <- readIORef calls
      let delta field = field (eps_stats after) - field (eps_stats before)
          bytecode = length (moduleEnvToList (eps_iface_bytecode after))
      unless (delta n_decls_out > 0 && delta n_ifaces_in > 0) $
        fail "second importer did not force deferred package declarations and dependencies"
      unless (null hooksLive && not tmpLive && lateCalls == 0 && unfoldings > 0 && bytecode == 0) $
        fail ("shared packages inherited private state (hooks live, tmp live, late hooks, unfoldings, bytecode actions): "
          ++ show (hooksLive,tmpLive,lateCalls,unfoldings,bytecode))
      -- A fresh EPS must neither follow the shared loader nor change ordinary
      -- GHC's interface policy.
      independent <- freshExactContext lane
      _ <- importFromPrivateScope independent
      standalone <- hscEPS independent
      unless (isJust (lookupModuleEnv (eps_iface_bytecode standalone) owner)) $
        fail "standalone package loader inherited the shared interface policy"

-- END releases the active environment while completed dependency owners stay
-- selectable from the fixed compiler universe in the next request.
compilerBootStateIsolation :: IO ()
compilerBootStateIsolation = withTiming $ withScratch $ \work -> do
  let helper = mkModuleName "BootDependency"
      target = work </> "BootTarget.hs"
  writeFile (work </> "BootDependency.hs")
    "module BootDependency where\nanswer :: Int\nanswer = 41\n"
  writeFile target "module BootTarget where\nimport BootDependency\n__result = answer + 1\n"
  withResidentCompilerScopes [work] $ \runScope -> do
    names <- runScope (pure ()) $ \scope -> do
      initial <- scopedRunGhc scope getSession
      unless (isNothing (lookupHpt (hsc_HPT initial) helper)) $
        fail "new compiler scope inherited a HOME interface before compilation"
      result <- scopedCompile scope (PreparedProducts Nothing) Set.empty GeneralCompile Nothing target [work] Nothing
      unless (fmap renderType (prResultType (pprPipelineResult result)) == Just "Int") $
        fail "boot-state producer changed the checked result type"
      observed <- scopedRunGhc scope getSession
      unless (isJust (lookupHpt (hsc_HPT observed) helper)) $
        fail "active attempt lost its actual completed HOME interface"
      pure (nsUniqChar (hsc_NC observed),nsNames (hsc_NC observed))
    runScope (pure ()) $ \scope -> do
      initial <- scopedRunGhc scope getSession
      unless (isNothing (lookupHpt (hsc_HPT initial) helper)
          && null (mgModSummaries' (hsc_mod_graph initial)) && null (hsc_targets initial)) $
        fail "END published the previous attempt's HOME table, graph or targets"
      unless (names == (nsUniqChar (hsc_NC initial),nsNames (hsc_NC initial))) $
        fail "new scope replaced the fixed boot NameCache owner"
      (result,diagnostics) <- captureDiagnostics $
        scopedCompile scope (PreparedProducts Nothing) Set.empty GeneralCompile Nothing target [work] Nothing
      unless (fmap renderType (prResultType (pprPipelineResult result)) == Just "Int"
          && isJust (lookupHpt (hsc_HPT (prHscEnv (pprPipelineResult result))) helper)
          && counterValues "transaction_reused_source_products" diagnostics == [1]) $
        fail ("fresh scope did not reuse its completed dependency after END: " ++ diagnostics)

-- SOURCE backedges must tie the current target's real TyCon, even when the
-- boot interface and dependency source are unchanged. Nominal eqType alone
-- cannot detect an old TyCon with the same Name and a stale representation.
lazySourceBackedge :: IO ()
lazySourceBackedge = withTiming $ withScratch $ \work -> do
  let target = work </> "LazyBackedgeTarget.hs"
      dependency = mkModuleName "LazyBackedgeDependency"
      fixture name = "test-source-boot/fixtures" </> name
      install name = copyFile (fixture name) target
      compile scope = scopedCompile scope (PreparedProducts Nothing) Set.empty GeneralCompile
        Nothing target [work] Nothing
      completed label expected scope = do
        (prepared,diagnostics) <- captureDiagnostics (compile scope)
        unless (counterValues "transaction_reused_source_products" diagnostics == [expected]) $
          fail (label ++ " did not exercise its expected source-reuse cut: " ++ diagnostics)
        home prepared
      home prepared = maybe (fail "SOURCE backedge lost its completed dependency") pure
        (lookupHpt (hsc_HPT (prHscEnv (pprPipelineResult prepared))) dependency)
      field label expected retained = do
        identifier <- case [value | value <- typeEnvIds (md_types (hm_details retained))
            , getOccString value == "observeToken"] of
          [value] -> pure value
          _ -> fail (label ++ ": SOURCE dependency lost its actual exported Id")
        actual <- case splitFunTys (idType identifier) of
          ([argument],_) | Just (owner,[]) <- splitTyConApp_maybe (scaledThing argument)
            , [constructor] <- tyConDataCons owner
            , [payload] <- DC.dataConOrigArgTys constructor -> pure (scaledThing payload)
          _ -> fail (label ++ ": SOURCE dependency retained an abstract boot TyCon")
        unless (eqType actual expected) $
          fail (label ++ ": SOURCE dependency retained the wrong target representation: " ++ renderType actual)
  forM_ ["LazyBackedgeDependency.hs","LazyBackedgeTarget.hs-boot"] $ \name ->
    copyFile (fixture name) (work </> name)
  install "LazyBackedgeTarget.hs"
  withResidentCompilerScopes [work] $ \runScope -> do
    -- Force the retained HMI only after its producing request and compiler-view
    -- directory have ended; the lazy HOME knot must retain actual inputs.
    retained <- runScope (pure ()) (completed "cold SOURCE backedge" 0)
    field "cold retained" intTy retained
    warm <- runScope (pure ()) (completed "warm SOURCE backedge" 1)
    field "unchanged warm" intTy warm
    -- B depends on the unchanged SOURCE boot summary. Its source, boot
    -- dependency digest and exact inputs still match; GHC reties its details
    -- against the changed ordinary target without a new B frontend.
    install "LazyBackedgeTargetChanged.hs"
    changed <- runScope (pure ()) (completed "changed SOURCE backedge" 1)
    field "changed warm" boolTy changed
    field "original after target change" intTy retained
  -- An independently booted compiler supplies the changed-source oracle.
  withResidentCompilerScopes [work] $ \runScope ->
    runScope (pure ()) (\scope -> completed "independent cold SOURCE backedge" 0 scope >>= field "independent cold" boolTy)

-- Two real boot backedges leave an ordinary memo owner visible as a boot
-- dependency during Make. Each target gets an independently seeded history;
-- choosing a target from timing output would assume its load order is stable.
twoBootWarmTarget :: IO ()
twoBootWarmTarget = withTiming $
  forM_ [("TwoBootA","TwoBootB",intTy),("TwoBootB","TwoBootA",boolTy)] $
    \(targetName,dependencyName,resultType) -> withScratch $ \work -> do
      let files = ["TwoBootA.hs","TwoBootA.hs-boot","TwoBootB.hs","TwoBootB.hs-boot","TwoBootEntry.hs"]
          fixture file = "test-source-boot/fixtures" </> file
          compile file scope = scopedCompile scope (PreparedProducts Nothing) Set.empty GeneralCompile
            Nothing (work </> file) [work] Nothing
          homes prepared = forM ["TwoBootA","TwoBootB"] $ \name ->
            maybe (fail ("two-boot completion lost " ++ name)) pure
              (lookupHpt (hsc_HPT (prHscEnv (pprPipelineResult prepared))) (mkModuleName name))
          field label exported expected home = do
            identifier <- case [value | value <- typeEnvIds (md_types (hm_details home))
                , getOccString value == exported] of
              [value] -> pure value
              _ -> fail (label ++ ": two-boot HOME lost exported " ++ exported)
            actual <- case splitFunTys (idType identifier) of
              ([argument],_) | Just (owner,[]) <- splitTyConApp_maybe (scaledThing argument)
                , [constructor] <- tyConDataCons owner
                , [payload] <- DC.dataConOrigArgTys constructor -> pure (scaledThing payload)
              _ -> fail (label ++ ": two-boot HOME retained an abstract boot TyCon for " ++ exported)
            unless (eqType actual expected) $
              fail (label ++ ": two-boot HOME retained the wrong payload for " ++ exported
                ++ ": " ++ renderType actual)
          fields label retained = case retained of
            [homeA,homeB] -> do
              field label "fromB" boolTy homeA
              field label "fromA" intTy homeB
            _ -> fail (label ++ ": two-boot completion changed its owner count")
          frontend decision name diagnostics = any (\line -> all (`isInfixOf` line)
            ["\"stage\":\"source_frontend\"","\"decision\":\"" ++ decision ++ "\""
            ,"\"module\":\"" ++ name ++ "\""]) (lines diagnostics)
          complete label expected file scope = do
            hPutStrLn stderr ("two-boot request starting: " ++ label)
            (prepared,diagnostics) <- captureDiagnostics (compile file scope)
            unless (null (pprAcceptedCandidates prepared)
                && counterValues "transaction_reused_source_products" diagnostics == [expected]
                && dependencyCacheSafe (preparedFreshDependencies prepared)
                && dependencySelectionComplete (preparedFreshDependencies prepared)) $
              fail (label ++ ": two-boot request lost its genuine memo/source premise: " ++ diagnostics)
            pure (prepared,diagnostics)
      forM_ files $ \file -> copyFile (fixture file) (work </> file)
      originalBytes <- mapM (BS.readFile . (work </>)) files
      withResidentCompilerScopes [work] $ \runScope -> do
        cold <- runScope (pure ()) $ \scope -> do
          (prepared,diagnostics) <- complete ("cold Entry for " ++ targetName) 0 "TwoBootEntry.hs" scope
          unless (all (\name -> frontend "work" name diagnostics) ["TwoBootA","TwoBootB"]) $
            fail ("two-boot seed did not compile both ordinary owners: " ++ diagnostics)
          homes prepared
        -- Observe actual returned HPT details after END, rather than the
        -- finalized product map or the restoration helper's classification.
        fields ("cold retained for " ++ targetName) cold
        currentBytes <- mapM (BS.readFile . (work </>)) files
        unless (currentBytes == originalBytes) (fail "two-boot fixture changed before warm request")
        warm <- runScope (pure ()) $ \scope -> do
          (prepared,diagnostics) <- complete ("warm " ++ targetName) 1 (targetName ++ ".hs") scope
          unless (frontend "work" targetName diagnostics && frontend "hit" dependencyName diagnostics
              && not (frontend "work" dependencyName diagnostics)
              && maybe False (`eqType` resultType) (prResultType (pprPipelineResult prepared))) $
            fail ("warm " ++ targetName ++ ": two-boot target/memo frontier differs: " ++ diagnostics)
          homes prepared
        fields ("warm " ++ targetName) warm
        fields ("cold after warm " ++ targetName) cold

-- Deferring an accepted candidate also defers its source importers from Make.
-- A validated importer memo must remain installed when the deferred graph is
-- empty, so native preparation can consume its actual completed HOME owner.
candidateDeferredMemoHome :: IO ()
candidateDeferredMemoHome = withTiming $ withScratch $ \work -> do
  let target = work </> "MemoReuseTarget.hs"
      dependency = mkModuleName "MemoReuseDependency"
      frontend diagnostics = any (\line -> all (`isInfixOf` line)
        ["\"stage\":\"source_frontend\"", "\"decision\":\"work\"", "\"module\":\"MemoReuseDependency\""]) (lines diagnostics)
  forM_ ["OptionalAnchor.hs", "MemoReuseDependency.hs", "MemoReuseTarget.hs"] $ \name ->
    copyFile ("test-source-boot/fixtures" </> name) (work </> name)
  original <- runPipelineSelected (PreparedProducts Nothing) target [work]
  originalFixture <- capturePreparedFixture work original
  writeManifestFor ["OptionalAnchor"] work originalFixture
  candidates <- readModuleCandidates (manifest work) >>= either fail pure
  candidate <- case candidates of
    [value] | candidateModule value == "OptionalAnchor" -> pure value
    _ -> fail "deferred memo fixture requires one genuine candidate leaf"
  withResidentCompilerScopes [work] $ \runScope -> do
    let prepare scope = scopedCompile scope (PreparedProducts (Just (manifest work))) Set.empty GeneralCompile
          Nothing target [work] Nothing
        completed label reused scope = do
          (prepared,diagnostics) <- captureDiagnostics (prepare scope)
          unless (map candidateOriginalIdentity (pprAcceptedCandidates prepared)
              == [candidateOriginalIdentity candidate]
              && counterValues "candidate_executable_required" diagnostics == [0]
              && counterValues "transaction_reused_source_products" diagnostics == [reused]) $
            fail (label ++ ": missing accepted candidate or expected deferred source-memo cut: " ++ diagnostics)
          unless (frontend diagnostics == (reused == 0)) $
            fail (label ++ ": unexpected deferred importer frontend: " ++ diagnostics)
          home <- maybe (fail (label ++ ": deferred importer lost its completed HOME")) pure
            (lookupHpt (hsc_HPT (prHscEnv (pprPipelineResult prepared))) dependency)
          unless (moduleName (mi_module (hm_iface home)) == dependency
              && any ((== "answer") . getOccString) (typeEnvIds (md_types (hm_details home)))
              && "MemoReuseDependency" `elem` preparedNames prepared
              && fmap renderType (prResultType (pprPipelineResult prepared)) == Just "Int") $
            fail (label ++ ": deferred importer HOME or native preparation was incomplete")
    runScope (pure ()) (completed "cold candidate importer" 0)
    runScope (pure ()) (completed "warm candidate importer" 1)

-- A candidate can defer an entire SOURCE component. Its reused importer's
-- details must still refer to the current target representation across END.
candidateDeferredSourceBackedge :: IO ()
candidateDeferredSourceBackedge = candidateDeferredSourceBackedgeAt True

candidateDeferredAcyclicSourceBackedge :: IO ()
candidateDeferredAcyclicSourceBackedge = candidateDeferredSourceBackedgeAt False

candidateDeferredSourceBackedgeAt :: Bool -> IO ()
candidateDeferredSourceBackedgeAt cyclic = withTiming $ withScratch $ \work -> do
  let provider = work </> "LazyBackedgeTarget.hs"
      target = if cyclic then provider else work </> "LazyBackedgeRequest.hs"
      dependency = mkModuleName "LazyBackedgeDependency"
      fixture name = "test-source-boot/fixtures" </> name
      install name = copyFile (fixture name) provider
      home prepared = maybe (fail "candidate SOURCE backedge lost its completed dependency") pure
        (lookupHpt (hsc_HPT (prHscEnv (pprPipelineResult prepared))) dependency)
      homes prepared = do
        sourceHome <- home prepared
        if cyclic then pure [sourceHome] else do
          relay <- maybe (fail "candidate SOURCE backedge lost its transitive importer HOME") pure
            (lookupHpt (hsc_HPT (prHscEnv (pprPipelineResult prepared))) (mkModuleName "LazyBackedgeRelay"))
          pure [sourceHome,relay]
      field label expected retained = do
        identifier <- case [value | value <- typeEnvIds (md_types (hm_details retained))
            , getOccString value `elem` ["observeToken","relayToken"]] of
          [value] -> pure value
          _ -> fail (label ++ ": candidate SOURCE dependency lost its exported Id")
        actual <- case splitFunTys (idType identifier) of
          ([argument],_) | Just (owner,[]) <- splitTyConApp_maybe (scaledThing argument)
            , [constructor] <- tyConDataCons owner
            , [payload] <- DC.dataConOrigArgTys constructor -> pure (scaledThing payload)
          _ -> fail (label ++ ": candidate SOURCE dependency retained an abstract boot TyCon")
        unless (eqType actual expected) $
          fail (label ++ ": candidate SOURCE dependency retained the wrong target representation: " ++ renderType actual)
  forM_ ["OptionalAnchor.hs","LazyBackedgeTarget.hs-boot"] $ \name ->
    copyFile (fixture name) (work </> name)
  copyFile (fixture "LazyBackedgeCandidateDependency.hs") (work </> "LazyBackedgeDependency.hs")
  unless cyclic $ forM_ ["LazyBackedgeRelay.hs","LazyBackedgeRequest.hs"] $ \name ->
    copyFile (fixture name) (work </> name)
  install (if cyclic then "LazyBackedgeTarget.hs" else "LazyBackedgeIndependentTarget.hs")
  candidate <- withResidentCompilerScopes [work] $ \runScope -> do
    retained <- runScope (pure ()) $ \scope -> do
      (prepared,diagnostics) <- captureDiagnostics $
        scopedCompile scope (PreparedProducts Nothing) Set.empty GeneralCompile Nothing target [work] Nothing
      unless (counterValues "transaction_reused_source_products" diagnostics == [0]) $
        fail ("candidate SOURCE seed unexpectedly reused a memo: " ++ diagnostics)
      captured <- capturePreparedFixture work prepared
      writeManifestFor ["OptionalAnchor"] work captured
      homes prepared
    mapM_ (field "original retained" intTy) retained
    candidates <- readModuleCandidates (manifest work) >>= either fail pure
    candidate <- case candidates of
      [value] | candidateModule value == "OptionalAnchor" -> pure value
      _ -> fail "candidate SOURCE fixture requires one genuine candidate leaf"
    let completed label expected reused = runScope (pure ()) $ \scope -> do
          (prepared,diagnostics) <- captureDiagnostics $
            scopedCompile scope (PreparedProducts (Just (manifest work))) Set.empty GeneralCompile
              Nothing target [work] Nothing
          unless (map candidateOriginalIdentity (pprAcceptedCandidates prepared)
              == [candidateOriginalIdentity candidate]
              && counterValues "candidate_executable_required" diagnostics == [0]
              && counterValues "transaction_reused_source_products" diagnostics == [reused]
              && all (\name -> any (\line -> all (`isInfixOf` line)
                  ["\"stage\":\"source_frontend\"", "\"decision\":\"hit\"", "\"module\":\"" ++ name ++ "\""])
                    (lines diagnostics))
                  (if cyclic then ["LazyBackedgeDependency"] else ["LazyBackedgeDependency","LazyBackedgeRelay"])) $
            fail (label ++ ": candidate SOURCE memo/deferral premise failed: " ++ diagnostics)
          homes prepared >>= mapM_ (field label expected)
    completed "unchanged candidate SOURCE backedge" intTy (if cyclic then 1 else 3)
    install (if cyclic then "LazyBackedgeTargetChanged.hs" else "LazyBackedgeIndependentTargetChanged.hs")
    -- A changed ordinary provider makes GHC recheck its acyclic importers.
    -- Their selected memo hits are distinct from products surviving Make.
    completed "changed candidate SOURCE backedge" boolTy (if cyclic then 1 else 0)
    mapM_ (field "original retained after candidate target change" intTy) retained
    pure candidate
  -- Cold candidate preparation must preserve the same SOURCE load boundary,
  -- independently of whether any completed source memo has been retained.
  withResidentCompilerScopes [work] $ \runScope -> runScope (pure ()) $ \scope -> do
    (prepared,diagnostics) <- captureDiagnostics $
      scopedCompile scope (PreparedProducts (Just (manifest work))) Set.empty GeneralCompile
        Nothing target [work] Nothing
    unless (map candidateOriginalIdentity (pprAcceptedCandidates prepared)
        == [candidateOriginalIdentity candidate]
        && counterValues "candidate_executable_required" diagnostics == [0]
        && counterValues "transaction_reused_source_products" diagnostics == [0]) $
      fail ("cold candidate SOURCE preparation missed its fresh/candidate premises: " ++ diagnostics)
    homes prepared >>= mapM_ (field "independent cold candidate SOURCE" boolTy)
  withResidentCompilerScopes [work] $ \runScope -> runScope (pure ()) $ \scope -> do
    (prepared,diagnostics) <- captureDiagnostics $
      scopedCompile scope (PreparedProducts Nothing) Set.empty GeneralCompile Nothing target [work] Nothing
    unless (counterValues "transaction_reused_source_products" diagnostics == [0]) $
      fail ("independent candidate SOURCE oracle unexpectedly reused a memo: " ++ diagnostics)
    homes prepared >>= mapM_ (field "independent cold candidate SOURCE oracle" boolTy)

-- The successful package lookup is still reachable through the next
-- attempt's Finder. The source attempt's output directories must not be.
{-# NOINLINE importWithPrivateOutputs #-}
importWithPrivateOutputs
  :: FilePath -> HscEnv
  -> IO (HscEnv, Module, BS.ByteString, Weak FilePath, Weak FilePath, Weak (IORef Int))
importWithPrivateOutputs work initial = do
  objects <- evaluate (work </> "private-objects")
  hie <- evaluate (work </> "private-hie")
  weakObjects <- mkWeakPtr objects Nothing
  weakHie <- mkWeakPtr hie Nothing
  visits <- newIORef (0 :: Int)
  weakVisits <- mkWeakIORef visits (pure ())
  let observe cache key = do
        modifyIORef' visits (+1)
        lookupFinderCache cache key
      flags = (hsc_dflags initial) {objectDir=Just objects,hieDir=Just hie}
      mark env = env {hsc_dflags=flags,hsc_FC=(hsc_FC env) {lookupFinderCache=observe (hsc_FC env)}}
  -- Neither constructing the package cache nor adding a lookup should
  -- keep the issuing environment alive.
  packages <- newPackageFinderFacts (mark initial)
  attempt <- mark <$> forkExactContextWithPackageFacts packages initial
  (location,owner) <- findImportedModule attempt (mkModuleName "Data.List") NoPkgQual >>= \case
    Found location owner | not (isHomeUnit (hsc_home_unit attempt) (moduleUnit owner)) ->
      pure (location,owner)
    _ -> fail "private Finder did not select installed Data.List"
  installed <- BS.readFile (ml_hi_file location)
  when (BS.null installed) (fail "empty installed Data.List interface")
  -- GHC.Prim has a deliberately absent location. A failed package
  -- search carries a lazy list of attempted paths.
  let exact target = findExactModule (hsc_FC attempt) (initFinderOpts flags)
        (fmap (initFinderOpts . homeUnitEnv_dflags) (hsc_HUG attempt))
        (hsc_units attempt) (hsc_home_unit_maybe attempt) target
      primitive = toUnitId <$> gHC_PRIM
      missing = mkModule (moduleUnit primitive) (mkModuleName "NoInstalledPrimitiveModule")
  exact primitive >>= \case
    InstalledFound _ selected | selected == primitive -> pure ()
    _ -> fail "package Finder lost the compiler primitive"
  exact missing >>= \case
    InstalledNotFound (_:_) _ -> pure ()
    _ -> fail "a missing installed package module resolved"
  count <- readIORef visits
  unless (count > 0) (fail "private Finder observation did not run")
  next <- forkExactContextWithPackageFacts packages initial
  lookupFinderCache (hsc_FC next) (GWIB missing NotBoot) >>= \case
    Just (InstalledNotFound (_:_) _) -> pure ()
    _ -> fail "real installed package miss was lost between attempts"
  pure (next,owner,installed,weakObjects,weakHie,weakVisits)

packageFinderLifetime :: IO ()
packageFinderLifetime = withScratch $ \work -> do
  libdir <- getLibdir
  runGhc (Just libdir) $ do
    flags <- getSessionDynFlags
    _ <- setSessionDynFlags flags
    initial <- getSession
    liftIO $ do
      (next,owner,installed,weakObjects,weakHie,weakVisits) <- importWithPrivateOutputs work initial
      performGC >> performGC
      retainedObjects <- isJust <$> deRefWeak weakObjects
      retainedHie <- isJust <$> deRefWeak weakHie
      retainedFinder <- isJust <$> deRefWeak weakVisits
      when (retainedObjects || retainedHie || retainedFinder) $
        fail ("shared package cache retained request (objects,hie,finder): "
          ++ show (retainedObjects,retainedHie,retainedFinder))
      let key = GWIB (toUnitId <$> owner) NotBoot
      lookupFinderCache (hsc_FC next) key >>= \case
        Just (InstalledFound location actual) | actual == (toUnitId <$> owner) -> do
          bytes <- BS.readFile (ml_hi_file location)
          unless (installed == bytes) (fail "retained Finder changed installed package bytes")
          let outputs = [ml_obj_file location, ml_dyn_obj_file location, ml_hie_file location]
          when (any (work `isPrefixOf`) outputs) $
            fail "shared package metadata retained a request output directory"
          -- A new resolution to equal bytes at another path is still new.
          witness <- packageImportRoot next owner >>= either fail pure
          let alternate = work </> "rerouted.hi"
          BS.writeFile alternate installed
          addModuleToFinder (hsc_FC next) (GWIB owner NotBoot) location {ml_hi_file=alternate}
          actualRoot <- packageImportRoot next owner >>= either fail pure
          unless (witness /= actualRoot && actualRoot == witness {packagePath=alternate}) $
            fail "detaching package locations erased a Finder reroute"
        _ -> fail "no retained package observation to check"

-- A malformed sidecar can name the compiler primitive as the owner of a
-- real installed interface. GHC.Prim.Ext is a distinct, ordinary package input.
packagePrimitiveRootRefusal :: IO ()
packagePrimitiveRootRefusal = do
  libdir <- getLibdir
  runGhc (Just libdir) $ do
    flags <- getSessionDynFlags
    _ <- setSessionDynFlags flags
    env <- getSession
    liftIO $ do
      extension <- findImportedModule env (mkModuleName "GHC.Prim.Ext") NoPkgQual >>= \case
        Found _ owner -> pure owner
        _ -> fail "GHC did not resolve installed GHC.Prim.Ext"
      ordinary <- packageImportRoot env extension >>= either fail pure
      readCapturedDefiningInterface env extension >>= \case
        Right (iface,location,body)
          | mi_module iface == extension && ml_hi_file location == packagePath ordinary
          , artifactSha256 body == packageSha256 ordinary -> pure ()
        _ -> fail "the installed GHC.Prim.Ext interface did not match its package witness"
      readPackageInterface env gHC_PRIM >>= \case
        Right (iface,_) | mi_module iface == gHC_PRIM -> pure ()
        _ -> fail "GHC lost its static primitive metadata"
      readCapturedDefiningInterface env gHC_PRIM >>= \case
        Left (ExactInterfaceFinderFailure _) -> pure ()
        Left reason -> fail ("primitive lookup attempted a file read " ++ show reason)
        Right _ -> fail "GHC.Prim acquired a captured interface file"
      let malformed = ordinary
            { packageUnit = unitString (moduleUnit gHC_PRIM)
            , packageModule = moduleNameString (moduleName gHC_PRIM) }
      withPackageRootObservations env $ \observations -> do
        validatePackageImportRootWithin observations ordinary >>= either fail pure
        validatePackageImportRootWithin observations malformed >>= \case
          Left _ -> pure ()
          Right () -> fail "GHC.Prim claimed the installed interface for GHC.Prim.Ext"
        packageImportRootWithin observations gHC_PRIM >>= \case
          Left _ -> pure ()
          Right _ -> fail "the compiler primitive acquired a package path"
        validatePackageImportRootWithin observations ordinary >>= either fail pure

-- A single Finder/EPS may only serve one interface profile. GHC restores
-- the active HOME unit's flags on module switches.
packageFinderWays :: IO ()
packageFinderWays = do
  libdir <- getLibdir
  runGhc (Just libdir) $ do
    flags <- getSessionDynFlags
    _ <- setSessionDynFlags flags
    initial <- getSession
    liftIO $ do
      let parse flag = do
            (effective,[],_) <- parseDynamicFilePragma (hsc_dflags initial) [noLoc flag]
            pure effective
          route env = findImportedModule env (mkModuleName "Data.List") NoPkgQual >>= \case
            Found location owner | not (isHomeUnit (hsc_home_unit env) (moduleUnit owner)) ->
              pure (ml_hi_file location)
            _ -> fail "GHC did not resolve the installed Data.List interface"
          mismatch flag action = try (void action) >>= \case
            Left ExactContextPackageWaysMismatch -> pure ()
            Left failure -> throwIO failure
            Right () -> fail ("package Finder admitted incompatible interface ways " ++ flag)
      packages <- newPackageFinderFacts initial
      original <- forkExactContextWithPackageFacts packages initial >>= route
      forM_ ["-dynamic","-prof"] $ \flag -> do
        changed <- parse flag
        isolated <- initFinderCache
        let switched = hscSetFlags changed initial
            activeOnly = initial {hsc_dflags=changed}
            homeOnly = switched {hsc_dflags=hsc_dflags initial}
        fresh <- route switched {hsc_FC=isolated}
        when (original == fresh) (fail ("flag did not change the GHC package lookup " ++ flag))
        mismatch flag (forkExactContextWithPackageFacts packages switched)
        forM_ [activeOnly,homeOnly] $ \inconsistent -> do
          mismatch flag (newPackageFinderFacts inconsistent)
          mismatch flag (forkExactContextWithPackageFacts packages inconsistent)
      let oneShot = hscSetFlags ((hsc_dflags initial) {ghcMode=OneShot}) initial
      try (void (newPackageFinderFacts oneShot {hsc_dflags=hsc_dflags initial})) >>= \case
        Left ExactContextRequiresCompilationManager -> pure ()
        Left failure -> throwIO failure
        Right () -> fail "package Finder admitted restorable OneShot flags"
      forM_ ["-threaded","-debug","-Wno-orphans"] $ \flag -> do
        allowed <- parse flag
        next <- forkExactContextWithPackageFacts packages (hscSetFlags allowed initial)
        actual <- route next
        unless (original == actual) (fail ("compatible package route changed " ++ flag))

-- Observe actual GHC finder operations, without timing thresholds or compiler
-- authority fixtures. A missing package key must never consult an ancestor
-- attempt; package results survive while source choices and file hashes do not.
packageFinderHistoryIsolation :: IO ()
packageFinderHistoryIsolation = withScratch $ \work -> do
  libdir <- getLibdir
  runGhc (Just libdir) $ do
    flags <- getSessionDynFlags
    _ <- setSessionDynFlags flags
    initial <- getSession
    liftIO $ do
      packages <- newPackageFinderFacts initial
      ancestorLookups <- newIORef (0 :: Int)
      let packageOwnerUnit = toUnitId (moduleUnit gHC_PRIM)
          missing = GWIB (mkModule packageOwnerUnit (mkModuleName "MissingPackageFinderModule")) NotBoot
          known = GWIB (mkModule packageOwnerUnit (mkModuleName "KnownPackageFinderModule")) NotBoot
          observe env = env {hsc_FC = (hsc_FC env)
            {lookupFinderCache = \key -> do
              modifyIORef' ancestorLookups (+1)
              lookupFinderCache (hsc_FC env) key}}
      completed <- foldM (\previous _ -> do
          attempt <- forkExactContextWithPackageFacts packages (observe previous)
          result <- lookupFinderCache (hsc_FC attempt) missing
          unless (isNothing result) (fail "absent package key gained a finder result")
          pure attempt) initial [1 .. 64 :: Int]
      consulted <- readIORef ancestorLookups
      unless (consulted == 0) $
        fail ("negative package lookup walked completed attempts: " ++ show consulted)
      addToFinderCache (hsc_FC completed) known (InstalledNotFound [] (Just packageOwnerUnit))
      next <- forkExactContextWithPackageFacts packages completed
      lookupFinderCache (hsc_FC next) known >>= \case
        Just (InstalledNotFound [] (Just owner)) | owner == packageOwnerUnit -> pure ()
        _ -> fail "fixed-universe package result was lost between attempts"
      let firstRoot = work </> "first"
          secondRoot = work </> "second"
          name = mkModuleName "FinderHomeChoice"
          source root = root </> "FinderHomeChoice.hs"
          choose root env = env {hsc_dflags = (hsc_dflags env)
            {importPaths = [root], ghcMode = CompManager}}
          requireSource env expected = findImportedModule env name NoPkgQual >>= \case
            Found location _ | ml_hs_file location == Just expected -> pure ()
            _ -> fail ("home finder did not select current source root " ++ expected)
      createDirectory firstRoot
      createDirectory secondRoot
      writeFile (source firstRoot) "module FinderHomeChoice where\nvalue = (41 :: Int)\n"
      writeFile (source secondRoot) "module FinderHomeChoice where\nvalue = (42 :: Int)\n"
      first <- choose firstRoot <$> forkExactContextWithPackageFacts packages next
      requireSource first (source firstRoot)
      firstHash <- lookupFileCache (hsc_FC first) (source firstRoot)
      second <- choose secondRoot <$> forkExactContextWithPackageFacts packages first
      requireSource second (source secondRoot)
      requireSource first (source firstRoot)
      writeFile (source firstRoot) "module FinderHomeChoice where\nvalue = (43 :: Int)\n"
      changedHash <- lookupFileCache (hsc_FC second) (source firstRoot)
      retainedHash <- lookupFileCache (hsc_FC first) (source firstRoot)
      unless (changedHash /= firstHash && retainedHash == firstHash) $
        fail "attempt file hashes shared mutable state or inherited stale bytes"
      flushFinderCaches (hsc_FC second) (hsc_unit_env second)
      requireSource first (source firstRoot)
      lookupFinderCache (hsc_FC second) known >>= \case
        Just (InstalledNotFound [] (Just owner)) | owner == packageOwnerUnit -> pure ()
        _ -> fail "flushing an attempt discarded fixed-universe package facts"
      rollback <- choose firstRoot <$> forkExactContextWithPackageFacts packages first
      requireSource rollback (source firstRoot)
      rollbackHash <- lookupFileCache (hsc_FC rollback) (source firstRoot)
      unless (rollbackHash == changedHash) $
        fail "rollback attempt inherited the completed environment's old file hash"

-- Command-line parsing sets the process policy. Per-module flags must stay
-- local to their own returned DynFlags, even while a sibling is compiling.
filePragmaIsolation :: IO ()
filePragmaIsolation = do
  libdir <- getLibdir
  runGhc (Just libdir) $ do
    flags <- getSessionDynFlags
    liftIO $ bracket (readIORef v_unsafeHasPprDebug) (writeIORef v_unsafeHasPprDebug) $ \_ -> do
      let debug = [noLoc "-dppr-debug"]
      (configured,[],_) <- parseDynamicFlagsCmdLine flags debug
      enabled <- readIORef v_unsafeHasPprDebug
      unless (enabled && hasPprDebug configured) $
        fail "command-line flags did not set global pretty printing"
      (_,[],_) <- parseDynamicFlagsCmdLine flags []
      initial <- readIORef v_unsafeHasPprDebug
      when initial (fail "compiler boot should restore ordinary pretty printing")
      (local,[],_) <- parseDynamicFilePragma flags debug
      unless (hasPprDebug local) (fail "file pragma did not configure its own module")
      leaked <- readIORef v_unsafeHasPprDebug
      when leaked (fail "file pragma changed sibling compiler diagnostics")

-- GHC's fixed package set still contains orphan family equations.
-- The same lookup before and after a sibling import must agree.
sharedPackageFamilyIsolation :: IO ()
sharedPackageFamilyIsolation = withScratch $ \work -> do
  let bare = work </> "FamilyBare.hs"
      explicit = work </> "FamilyExplicit.hs"
      transitive = work </> "FamilyTransitive.hs"
      fixture name imports = unlines $
        [ "{-# LANGUAGE TypeFamilies #-}"
        , "module " ++ name ++ " where"
        , "import GHC.Types.Error (DiagnosticOpts)"
        , "import GHC.Driver.Errors.Types (DriverMessage, DriverMessageOpts)"
        ] ++ imports ++
        [ "witness :: DriverMessageOpts -> DiagnosticOpts DriverMessage"
        , "witness = id" ]
  writeFile bare (fixture "FamilyBare" [])
  writeFile explicit (fixture "FamilyExplicit" ["import GHC.Driver.Errors.Ppr ()"])
  writeFile transitive (fixture "FamilyTransitive" ["import FamilyExplicit ()"])
  withResidentPipelineSelectedRequests [work] $ \runRequest -> do
    let check path = runRequest (pure ()) $ \compile ->
          void (compile CheckedEnvironment Set.empty GeneralCompile Nothing path [] Nothing)
        omitted label = sourceFailureDiagnostics (check bare) >>= \case
          Left ds | any (isInfixOf "DiagnosticOpts" . dMessage) ds -> pure ()
                  | otherwise -> fail (label ++ " unexpected rejection: " ++ show (map dMessage ds))
          Right _ -> fail (label ++ " orphan family instance leaked from another compilation")
    omitted "cold"
    check explicit
    omitted "warm"
    check transitive
    omitted "after transitive import"

-- A completed home interface can retain unforced package imports. Its lazy
-- actions must populate the same package owner used by the later consumer.
lazyHomePackageInstances :: IO ()
lazyHomePackageInstances = withScratch $ \work -> do
  let helperName = mkModuleName "LazyMemberHelper"
      dependencyName = mkModuleName "LazyMemberDependency"
      dependencySource = work </> "LazyMemberDependency.hs"
      helperSource = work </> "LazyMemberHelper.hs"
      consumerSource = work </> "LazyMemberConsumer.hs"
  writeFile dependencySource "module LazyMemberDependency where\ndata Payload = Payload\n"
  writeFile helperSource $ unlines
    [ "{-# LANGUAGE DataKinds, GADTs, FlexibleContexts, TypeOperators #-}"
    , "module LazyMemberHelper where"
    , "import Control.Monad.Freer (Eff, Member, send)"
    , "import LazyMemberDependency (Payload)"
    , "data Signal a where Signal :: Signal ()"
    , "data Hidden = Hidden Payload"
    , "instance Show Hidden where show _ = \"private home\""
    , "request :: Member Signal effects => Eff effects ()"
    , "request = send Signal"
    , "type SignalProgram = Eff '[Signal] ()"
    ]
  writeFile consumerSource $ unlines
    [ "{-# LANGUAGE DataKinds #-}"
    , "module LazyMemberConsumer where"
    , "import LazyMemberHelper"
    , "__result :: SignalProgram"
    , "__result = request"
    ]
  -- This first compile proves the ordinary source/package instance path.
  original <- runPipelineSelected (PreparedProducts Nothing) consumerSource [work]
  let producer = prHscEnv (pprPipelineResult original)
  home <- maybe (fail "Member producer omitted helper HMI") pure
    (lookupHpt (hsc_HPT producer) helperName)
  dependencyHome <- maybe (fail "Member producer omitted dependency HMI") pure
    (lookupHpt (hsc_HPT producer) dependencyName)
  requestId <- case [identifier | identifier <- typeEnvIds (md_types (hm_details home))
    , getOccString identifier == "request"] of
      [identifier] -> pure identifier
      _ -> fail "Member producer omitted its actual constrained helper"
  let (_,constraints,_) = tcSplitSigmaTy (idType requestId)
  memberName <- case [className cls | predicate <- constraints
    , Just (cls,_) <- [getClassPredTys_maybe predicate]] of
      [name] -> pure name
      _ -> fail "Member helper has another class constraint"
  let owner = mi_module (hm_iface home)
      interfaceDirectory = work </> "retained-interfaces"
      ifacePath = interfaceDirectory </> "LazyMemberHelper.hi"
      packageInstances env = do
        external <- hscEPS env
        pure (Set.fromList [is_dfun_name instance_ | instance_ <- instEnvElts (eps_inst_env external)
          , nameModule_maybe (is_cls_nm instance_) == nameModule_maybe memberName])
      requireModeFailure expected action = try (void action) >>= \case
        Left actual | actual == expected -> pure ()
        Left actual -> throwIO actual
        Right () -> fail "unsupported exact context acquired shared package state"
  createDirectory interfaceDirectory
  writeBinIface (targetProfile (hsc_dflags producer)) QuietBinIFace NormalCompression
    ifacePath (hm_iface home)
  let dependencyPath = interfaceDirectory </> "LazyMemberDependency.hi"
      dependencyOwner = mi_module (hm_iface dependencyHome)
  writeBinIface (targetProfile (hsc_dflags producer)) QuietBinIFace NormalCompression
    dependencyPath (hm_iface dependencyHome)
  bytes <- BS.readFile ifacePath
  dependencyBytes <- BS.readFile dependencyPath
  let artifact = ExactIfaceArtifact (unitString (moduleUnit owner))
        (moduleNameString (moduleName owner)) ifacePath (digest bytes) []
      dependencyArtifact = ExactIfaceArtifact (unitString (moduleUnit dependencyOwner))
        (moduleNameString (moduleName dependencyOwner)) dependencyPath (digest dependencyBytes) []
      consumerNodes = [ModuleNode [] summary | ModuleNode _ summary <- mgModSummaries' (hsc_mod_graph producer)
        , ms_mod_name summary == mkModuleName "LazyMemberConsumer"]
      consumerGraph = mkModuleGraph consumerNodes
  fresh <- freshExactContext producer
  packages <- newPackageFinderFacts fresh
  loaded <- readExactIfaceArtifacts fresh [artifact,dependencyArtifact] >>= either fail pure
  hydrated <- hydrateExactScope fresh loaded
  before <- packageInstances hydrated
  unless (Set.null before) $
    fail "Member interface fixture forced its package instances before the fork"
  requireModeFailure (ExactContextMissingHomeDependency owner dependencyOwner) $
    retainClosedHomeContext packages Nothing (hscUpdateHPT
      (filterHpt ((/= dependencyOwner) . mi_module . hm_iface)) hydrated)
  trimmed <- retainClosedHomeContext packages (Just owner) hydrated
  unless (isNothing (lookupHpt (hsc_HPT trimmed) helperName)
      && isJust (lookupHpt (hsc_HPT trimmed) dependencyName)) $
    fail "reusable context retained an unreferenced target HMI"
  let finderOwner = toUnitId (moduleUnit owner)
      finderKey = GWIB (mkModule finderOwner helperName) NotBoot
  addToFinderCache (hsc_FC hydrated) finderKey (InstalledNotFound [] (Just finderOwner))
  selected <- retainClosedHomeContext packages (Just dependencyOwner) hydrated
    {hsc_mod_graph=hsc_mod_graph producer,hsc_targets=hsc_targets producer}
  unless (null (mgModSummaries' (hsc_mod_graph selected)) && null (hsc_targets selected)
      && null (knotVarElems (hsc_type_env_vars selected))) $
    fail "reusable home context retained the completed request's graph, targets or knot variables"
  selectedFinder <- lookupFinderCache (hsc_FC selected) finderKey
  unless (isNothing selectedFinder) $
    fail "reusable home context retained a transient HOME Finder entry"
  removeDirectoryRecursive interfaceDirectory
  -- Selecting the genuine helper type forces its captured interface actions.
  selectedHome <- maybe (fail "fork lost the original helper") pure
    (lookupHpt (hsc_HPT selected) helperName)
  originalHome <- maybe (fail "hydration lost the original helper") pure
    (lookupHpt (hsc_HPT hydrated) helperName)
  originalIdentity <- evaluate originalHome >>= makeStableName
  selectedIdentity <- evaluate selectedHome >>= makeStableName
  unless (originalIdentity == selectedIdentity) $
    fail "reusable context replaced the successful HOME details knot"
  unless (isJust (lookupHpt (hsc_HPT selected) dependencyName)) $
    fail "reusable context discarded a target required by a retained HOME interface"
  selectedRequest <- case [identifier | identifier <- typeEnvIds (md_types (hm_details selectedHome))
    , getOccString identifier == "request"] of
      [identifier] -> pure identifier
      _ -> fail "fork lost the original request type"
  void (evaluate (length (showSDocUnsafe (ppr (idType selectedRequest)))))
  originalInstances <- packageInstances hydrated
  selectedInstances <- packageInstances selected
  unless (not (Set.null selectedInstances) && selectedInstances == originalInstances) $
    fail "lazy HMI imports populated a different package instance environment"
  -- Home instances and visibility remain in private HPTs, never package pools.
  let private = hscUpdateHPT (const emptyHomePackageTable) selected
      homeDfuns = Set.fromList (map is_dfun_name (instEnvElts (md_insts (hm_details selectedHome))))
  selectedExternal <- hscEPS selected
  let externalDfuns = Set.fromList (map is_dfun_name (instEnvElts (eps_inst_env selectedExternal)))
  unless (isNothing (lookupHpt (hsc_HPT private) helperName)
      && isJust (lookupHpt (hsc_HPT hydrated) helperName)
      && not (Set.null homeDfuns) && Set.null (Set.intersection homeDfuns externalDfuns)) $
    fail "home table replacement changed the retained original's visibility"
  lexical <- ghcOracleLexicalEnvironment consumerGraph [(artifact,[])] noCheckedValueImports selected
    >>= either fail pure
  removeFile helperSource
  libdir <- getLibdir
  runGhc (Just libdir) $ do
    setSession lexical
    case consumerNodes of
      [ModuleNode _ summary] -> void (parseModule summary >>= typecheckModule)
      _ -> liftIO (fail "Member fixture omitted its later consumer")
  -- Start both attempts before the first miss. A scrub during fork would
  -- be too early to prevent the second lookup succeeding with an empty iface.
  first <- forkExactContextWithPackageFacts packages private
  second <- forkExactContextWithPackageFacts packages private
  let requireMissing env = do
        missing <- initIfaceCheck (text "missing original home") env
          (loadInterface (text "negative home control") owner ImportBySystem)
        unless (case missing of MaybeErr.Failed _ -> True; _ -> False) $
          fail "absent original home unexpectedly loaded"
  requireMissing first
  requireMissing second
  negative <- hscEPS selected
  unless (isNothing (lookupModuleEnv (eps_PIT negative) owner)) $
    fail "failed HOME lookup entered the shared package table"
  recovered <- hydrateExactScope second loaded
  restored <- initIfaceCheck (text "restored original home") recovered
    (loadInterface (text "valid home after negative") owner ImportBySystem)
  unless (case restored of
      MaybeErr.Succeeded iface -> mi_module iface == owner
        && mi_iface_hash (mi_final_exts iface) == mi_iface_hash (mi_final_exts (hm_iface home))
      _ -> False) $ fail "valid HPT interface remained poisoned by its failed lookup"
  requireModeFailure ExactContextRequiresCompilationManager $
    retainClosedHomeContext packages Nothing
      (selected {hsc_dflags = (hsc_dflags selected) {ghcMode = OneShot}})
  let units = hsc_unit_env selected
      extraHome = toUnitId (stringToUnit "unsupported-second-home")
      multiHome = selected {hsc_unit_env = units {ue_home_unit_graph =
        unitEnv_insert extraHome (ue_currentHomeUnitEnv units) (ue_home_unit_graph units)}}
  requireModeFailure ExactContextRequiresSingleDefiniteHomeUnit $
    forkExactContextWithPackageFacts packages multiHome
  requireModeFailure ExactContextRequiresSingleDefiniteHomeUnit $
    forkExactContextWithPackageFacts packages (selected {hsc_unit_env = units
      {ue_home_unit_graph = unitEnv_delete (ue_current_unit units) (ue_home_unit_graph units)}})
  requireModeFailure ExactContextRequiresSingleDefiniteHomeUnit $
    forkExactContextWithPackageFacts packages (selected {hsc_unit_env = units
      {ue_home_unit_graph = unitEnv_insert (ue_current_unit units)
        ((ue_currentHomeUnitEnv units) {homeUnitEnv_home_unit = Nothing}) (ue_home_unit_graph units)}})
  -- A fresh EPS cannot service the original lazy declarations. Check the
  -- mismatch even before any new package data has been loaded.
  independent <- freshExactContext selected
  requireModeFailure ExactContextPackageOwnerMismatch $
    forkExactContextWithPackageFacts packages independent
  let names = hsc_NC selected
  otherNames <- readMVar (nsNames names) >>= newMVar
  requireModeFailure ExactContextPackageOwnerMismatch $
    forkExactContextWithPackageFacts packages (selected {hsc_NC = names {nsNames = otherNames}})
  -- A genuine positive interface in EPS must refuse the initial owner.
  external <- hscEPS selected
  faultyEPS <- ExternalUnitCache <$> newIORef
    (external {eps_PIT = extendModuleEnv (eps_PIT external) owner (hm_iface home)})
  requireModeFailure ExactContextContainsHomePackageInterface $
    newPackageFinderFacts (selected {hsc_unit_env = units {ue_eps = faultyEPS}})

-- Fixture requests pass the production pure admission before compiler binding.
admitFixtureRequest :: WorkerRequest -> AdmittedWorkerRequest
admitFixtureRequest request = either (error . show) id (admitWorkerRequest request)

-- Independent GHC oracle: preserve the hydrated HMI, including lazy closures,
-- while giving GHC the lexical graph used to consume it. A deleted interface
-- path stays deleted; the retained HPT must suffice. This is not a production
-- interface installer or a source/native permission issuer.
ghcOracleLexicalEnvironment :: ModuleGraph -> [(ExactIfaceArtifact, [(String,String)])]
  -> CheckedValueImportAuthority -> HscEnv -> IO (Either String HscEnv)
ghcOracleLexicalEnvironment graph lexical checked environment =
  case projectExactLexicalGraph graph lexical checked noGeneratedScaffoldImports environment of
    Left failure -> pure (Left failure)
    Right (projected,rows) -> do
      forM_ rows $ \(artifact,_) ->
        addHomeModuleToFinder (hsc_FC projected) (hsc_home_unit projected)
          (GWIB (mkModuleName (exactModule artifact)) NotBoot)
          (ms_location (exactInterfaceSummary projected artifact))
      pure (Right projected)


mixedAuthoredSourceCapture :: IO ()
mixedAuthoredSourceCapture = withTiming $ withScratch $ \work -> do
  let owner = SessionModule LibMod (Generation 2)
      source = replaceExtension (sessionHiPath work owner) "hs"
  createDirectoryIfMissing True (takeDirectory source)
  writeFile (work </> "AuthoredSupport.hs") $ unlines
    ["module AuthoredSupport where", "support :: Int", "support = 41"]
  writeFile source $ unlines
    ["module Tidepool.Session.Lib.G2 where", "import AuthoredSupport"
    ,"fixtureValue :: Int", "fixtureValue = support + 1"]
  path <- writeGenuineAuthoredDeclarationScope owner [work] source work
  scope <- readExactScope path >>= either fail pure
  let proofs = scopeModuleInterfaceProofs scope
  declaration <- maybe (fail "mixed capture omitted the authored native product") pure
    (Map.lookup ("main","Tidepool.Session.Lib.G2") proofs)
  support <- maybe (fail "mixed capture omitted the ordinary source product") pure
    (Map.lookup ("main","AuthoredSupport") proofs)
  unless (canonicalOrigin declaration == NativeAuthoredDeclaration (Generation 2)
      && isSourceOriginal (canonicalOrigin support))
    (fail "mixed capture confused native declarations and source originals")
