{-# LANGUAGE OverloadedStrings #-}
{-# LANGUAGE ForeignFunctionInterface #-}
{-# LANGUAGE PatternSynonyms #-}

module RequestInputsTest (unusedArgumentBoundaries, unusedPackageEvidence, worldOperandIdentityVectors, worldProductIdentityVectors, canonicalLoadInterruption, canonicalLoadFailureTransport, candidateNativeCensusTransport, diagnosticCounterCapture, ownedArenaRangeReads, artifactByteOwnership, sourceEvidenceEquality, worldDependencyEvidenceHistory, requestInputHistories, requestInputBoundaries, retainedCompilationPublication, fixtureIssuerCountingHistories, ownedScopeInputReuse, capturedCanonicalPromotionRefusesReadableMissingInputs, compilerTimingControl, validationTimingControl, compilerTimingRoundtrip, compilerTaskAttemptHistories, freshOutputSealSetLaws, worldRowBudgetChecks, compilerServiceBootBoundaries, worldTransportRelease, concurrentWorldCells, worldCellPlanReacquisition, worldCellAdmissionParse, worldSelectedHomeSupport, worldPackageRelationOffers, worldCanonicalOriginalReuse, worldCarriedImportTypes, worldCarriedLiteralBash, worldBashMixedInputs, worldImportProvenanceLaws, worldResidencyBoundaries, worldRecoveryCustody, worldRejectionDiagnosticBoundaries, worldValueTypeHistories, worldCapturedValueTypeHistories, worldHistoricalValueTypeSelections, bufferedImportSyntaxBoundaries, bufferedImportRefinementLineage) where

import Tidepool.Logging (withCompilerDiagnostics, captureDiagnosticScope, diagnosticSink)
import Tidepool.GhcPipeline (withConcurrentCompilerScopes, WorldCellStageIdentity(..), encodeWorldCellStageIdentity, PhasePreparationWork(..), pprNativeInputBasis, pprAcceptedCandidates, scopedParserFlags)
import Tidepool.RequestCompletion (finishCompletion, captureCompletion, completionResult, completionFailures, completionAsync, BodyOutcome(..), CleanupStage(CompilerScopeRestore), cleanupStage, cleanupException)
import Tidepool.WorkerServer (runWorkerLoop, WorkerResponse(..), NativeDemandExchange, NativeDemandReply(..), requireNativeDemandOwner)
import Tidepool.DependencyPlan (newCompilerDependencyBasis, captureSourceDependencies, freezeDependencyBasis, frozenDependencyGenerations, NativePreparationFailure(..))
import Tidepool.WorldImportBasis
  ( SourcelessDemandScope(..), PhysicalSourceDemandScope(..), WorldImportCandidate(..), WorldImportPath(..)
  , classifyWorldImportScopes, reachWorldImports, reachedOwners, coversTypeOwners, mergeWorldImportCandidates )
import Tidepool.Identity (nameSymbolIdentity)

import Control.Exception (AsyncException(ThreadKilled), Exception, IOException, SomeException, evaluate, bracket, bracket_, bracketOnError, onException, fromException, throwIO, try, finally, mask)
import Control.Concurrent (ThreadId, forkIO, forkFinally, killThread, myThreadId, throwTo, newMVar, newEmptyMVar, putMVar, takeMVar, readMVar, tryPutMVar, tryReadMVar, threadDelay)
import Control.Monad (filterM, (>=>), foldM, forM, forM_, replicateM_, unless, void, when)
import qualified Data.ByteString.Char8 as BS8
import qualified Data.ByteString as BS
import qualified Crypto.Hash.SHA256 as SHA
import qualified Crypto.Hash as Crypto
import Numeric (readHex)
import qualified Data.ByteString.Lazy as BL
import qualified Data.ByteString.Internal as BSI
import Data.IORef (IORef, newIORef, modifyIORef', atomicModifyIORef', readIORef, writeIORef)
import Data.Bits (xor)
import Data.List (sort, sortOn, isInfixOf, isPrefixOf, isSuffixOf, nub, permutations, stripPrefix, tails)
import Data.Maybe (isNothing, isJust)
import qualified Data.Map.Strict as Map
import qualified Data.Set as Set
import qualified Data.Text as T
import qualified Data.Text.Encoding as TE
import System.Environment (lookupEnv, setEnv, unsetEnv)
import System.Directory (canonicalizePath, copyFile, createDirectory, createDirectoryIfMissing, doesDirectoryExist, doesFileExist, getModificationTime, getPermissions, getTemporaryDirectory, listDirectory, makeAbsolute, removeFile, removeDirectory, renameDirectory, setPermissions, Permissions(..))
import System.Posix.Files (createSymbolicLink)
import System.FilePath ((</>), takeDirectory, makeRelative, takeExtension, dropExtension, pathSeparator)
import System.IO.Error (isDoesNotExistError)
import System.IO (hClose, hFlush, hGetLine, hPutStrLn, openTempFile, Handle, stderr, stdin, stdout)
import GHC.IO.Handle (hDuplicate, hDuplicateTo)
import Foreign.C.String (CString, withCString)
import Foreign.C.Types (CInt(..), CUInt(..))
import System.Posix.Types (Fd(..))
import System.Posix.IO (fdToHandle, closeFd, createPipe)
import System.Posix.Process (getProcessID)
import System.Process (readProcessWithExitCode, CreateProcess(..), StdStream(CreatePipe), callProcess, proc, waitForProcess, withCreateProcess)
import System.Exit (ExitCode(ExitSuccess))
import GHC.Conc (ThreadStatus(..), threadStatus)
import System.Timeout (timeout)
import Test.QuickCheck
import Test.QuickCheck.Random (mkQCGen)
import GHC.Driver.Env (HscEnv(..), hsc_HPT, hscUpdateHPT)
import GHC (getSession, setSession
  , Ghc, GhcPs, ParsedModule(..), Target(..), guessTarget, setTargets, depanal, parseModule
  , ms_mod_name, ms_hspp_opts, ms_textual_imps, ms_srcimps)
import GHC.Data.FastString (mkFastString)
import GHC.Data.Strict qualified as Strict
import GHC.Data.StringBuffer (stringToStringBuffer)
import GHC.Driver.Config.Parser (initParserOpts)
import GHC.Parser qualified as Parser
import GHC.Parser.Lexer (ParseResult(..), initParserState, unP)
import GHC.Parser.Annotation (getLocA)
import GHC.LanguageExtensions.Type (Extension(ImplicitPrelude))
import GHC.Hs (HsModule(..), ImportDecl(..), ImportDeclQualifiedStyle(..), ImportListInterpretation(..), IE(..), IEWrappedName(..))
import GHC.Types.Name.Reader (rdrNameOcc)
import GHC.Types.Name.Cache (NameCache(..))
import GHC.Types.SrcLoc (GenLocated(..), SrcSpan(..), mkRealSrcLoc, unLoc, getLoc, getBufSpan)
import GHC.Unit.Module.Graph (ModuleGraphNode(..), mgModSummaries')
import GHC.Data.ShortText qualified as PackageText
import GHC.Unit.Env (ue_setUnits)
import GHC.Unit.State (UnitState(..))
import GHC.Unit.Finder (FindResult(..), findImportedModule)
import GHC.Types.PkgQual (PkgQual(..))
import GHC.Unit.Info (unitImportDirs, unitLibraryDirs, unitLibraryDynDirs, unitIncludeDirs)
import GHC.Types.Unique.Map (mapUniqMap)
import GHC.Tc.Types (tcg_mod, tcg_dus)
import GHC.Types.TypeEnv (typeEnvIds, typeEnvTyCons)
import GHC.Types.Avail (availNames)
import GHC.Core.TyCon (tyConName, tyConDataCons)
import GHC.Core.Type (mkTyConApp)
import GHC.Core.DataCon (dataConName, dataConOrigArgTys)
import GHC.Core.Multiplicity (scaledThing)
import GHC.Core.TyCo.Compare (eqType)
import GHC.Core.Ppr ()
import GHC.Core (flattenBinds, maybeUnfoldingTemplate)
import GHC.Core.FVs (exprSomeFreeVars)
import GHC.Unit.Module.ModGuts (cg_binds)
import GHC.Utils.Outputable (ppr, showSDocUnsafe)
import GHC.Builtin.Types (intTy, boolTy)
import GHC.Types.Var (varName, isId)
import GHC.Types.Id (realIdUnfolding, isDataConWorkId_maybe)
import GHC.Types.Unique.Set (nonDetEltsUniqSet)
import GHC.Types.Name (nameModule_maybe, nameOccName)
import GHC.Types.Name.Set (allUses, elemNameSet)
import GHC.Types.Name.Occurrence (occNameString, mkTcOcc)
import GHC.Unit.Home.ModInfo (lookupHpt, addToHpt, hm_details, hm_iface)
import GHC.Unit.Module.ModIface (mi_exports, mi_module, mi_final_exts, mi_hash_fn)
import GHC.Unit.Module.ModDetails (md_types)
import GHC.Driver.Session (DynFlags, importPaths, xopt)
import GHC.Driver.Env (hsc_units)
import Control.Monad.IO.Class (liftIO)
import GHC.Unit.Finder (initFinderCache, addModuleToFinder)
import GHC.Unit.Finder.Types (FinderCache(..))
import GHC.Unit.Module (mkModule, mkModuleName, moduleUnit)
import GHC.Unit.Module.Location (ml_hi_file)
import GHC.Unit.Types (stringToUnit, unitString, GenWithIsBoot(..))
import Language.Haskell.Syntax.ImpExp (IsBootInterface(..))
import Tidepool.Binders (analyzeCellWithFlags, cellPlanPrologue, prologueImports, analyzeOrderedCellWithFlags, BoundBinder(..)
  , CellSourcePlan(..), CellAnalysisItem(..), cellAnalysisSource, TurnKind(..), StmtBinders(..), cellInferenceSegments
  , SegmentTemplate(..), prepareTypedSegmentSource, preparedTypedSegmentPlan, preparedTypedSegmentSource, preparedTypedSegmentOperations
  , issueTypedSegmentScaffold)
import qualified Tidepool.WorldSources as WorldSources
import Tidepool.DependencyEvidence
  ( DependencyEvidence(..), DependencySource(..), DependencyResolution(..), DependencyModule(..)
  , DependencyCandidate(LiteralCandidate), dependencyResolutionCandidates
  , captureDependencySearchPath, dependencyCandidates, writeWorldDependencyEvidence
  , DependencyImport(..), DependencyQualifier(..), ProductAvailability(..), encodeDependencyEvidence )
import Tidepool.ExactHydration (emptyHydratedInterfaceClosure, ExactIfaceArtifact(..), hydrateExactScope
  , readCapturedExactIfaceArtifacts
  , hydratedExactInterfaces, hydratedInterfaceProduct
  , hydratedExactEnvironment, bindHydratedInterfacePhase, InterfaceInputFailure(..), PhaseHomeOperation(..), PhaseHomeConflictReason(..), PhaseHomeMetadata(..))
import Tidepool.DeclarationJoin (DeclarationExport(..), ExportIdentity(..), interfaceExports, encodeDeclarationExports, normalizeDeclarationExports)
import Tidepool.ExactScope
  ( ExactScope, SourceSelectedOriginals(..), revalidateSourceSelectedOriginals, scopeManifestPath, scopeRequestSha256
  , encodeSourceSelectedOriginals, writeWorldSourceSelection
  , scopeInterfaces, scopeModuleInterfaceProofs, scopeProducerSha256, scopeProducts, scopeAvailableOriginalProducts, ExactProduct(..), ExactOriginalGroup(..)
  , canonicalCertificatePath, canonicalCertificateSha256, canonicalCoreArtifact, canonicalInterfaceInput, canonicalSourceImports, canonicalSourceSha256
  , CanonicalInterfaceProof, bindCanonicalProofInputs, captureCanonicalProofs, CanonicalInterfaceUse(..)
  , canonicalCorePath, canonicalCoreSha256, readExactScope, revalidateExactScope
  , ExactScopeValidationReason(..), revalidateExactScopesAtWithOutputs
  , FreshOutputSeals, emptyFreshOutputSeals, freshOutputSealsFromWrites, freshOutputSealFacts, appendFreshOutputSeals, writeFreshOutputStream
  , newWorldPrimaryDecoder, newWorldAdmissionReader, worldInputsSamePrimary
  , newExactInputOwner, newWorldInputReader, worldIfaceDecoder, readExactScopeWithOwner, scopeInterfaceBytes, readScopedInterfaces, reuseWorldDependencyEncoding
  , exactInputRetentionLimits, optionalInputByteLimit, commitWorldInputRetention, emptyWorldPayloads, publishModuleRowDonor, moduleRowRetention
  , acquireWorldPackageRelation
  , worldInputsLexicalSurface, worldLexicalImportLines, worldLexicalDeclaration, worldLexicalUnavailableValues, worldDeclarationInterface
  , WorldObservationProfile(..), worldLexicalObservation, worldObservationProfile
  , worldObservationFragment, worldObservationImports, worldObservationRequestTypes, worldObservationInputType
  , worldInputsSources, worldSourceDomainSha256
  , worldSourceRoots, worldSourceFiles, worldOriginalReferenceFor, worldOriginalReferenceBindings
  , readWorldSuccessorWithOwner, worldSuccessorFacts, worldSuccessorChangedAliases, worldInputsPayload
  , readWorldBindingInputs, worldBindingSymbol, worldBindingRow, worldBindingRowFactCID, worldBindingRowInterface
  , worldCellOperandIdentity, WorldCellOperandExposure(..), readWorldCellOperandWithOwner, worldCellOperandInterface, worldCellOperandTypes, worldCellOperandBinding, mergeWorldTypeInputs
  , readWorldInputsWithOwner, readWorldStringMap, WorldInputFacts, worldInputsIdentity, worldInputsIdentityBytes, worldInputsCompilerIdentity, worldInputsCompilerIdentityBytes, worldInputsBindings, worldInputsBindingScope, worldInputsRetainedCharge, worldInputsPrimaryIsEmpty, worldHasSelectedPrimary, worldHasSelectedSource, worldPrimaryKeysCoveredBy, readWorldTypeInputs, worldTypeEntryArtifact, worldTypeEntryInterface, worldTypeEntryPackages, worldTypeEntryEvidence, ExactInterfaceEvidence(..), canonicalOrigin, isSourceOriginal, WorldDeclarationBasis(..), hydrateWorldDeclarationInputs, verifiedWorldDeclarationInterface, verifiedWorldDeclarationExports, verifiedWorldDeclarationTypeInputs, WorldInputsFailure(..), WorldInputsFailureCause(..) )
import Tidepool.FatIface (readPackageInterface)
import Tidepool.CompilerRequest (withBoundCompilerRequest, withBoundCompilerRequestWithNativeDemand, runBoundWorldQuery, runBoundWorldCellPlan, boundWorldCellPreparation
  , prepareWorldCell, commitPreparedWorldDependencies, preparedCompilationPhasePreparationWork, preparedCompilationWarnings
  , preparedCompilationWorldInputs)
import Tidepool.WorkerDiagnostics (sourceFailureDiagnostics)
import Tidepool.ExtractRequest
  ( AdmittedWorkerRequest, admitWorkerRequest, WorkerRequest, ExactInputsRequest(..), ExactInputsAcquisition(..), EnsureExactInputsOutcome(..), ExactInputsRejection(InvalidRealization), WorldResidency(..), WorldNonRetentionReason(..), WorldAcquisitionMiss(..)
  , WorldCellRecipe(..), WorldCellOperandRequest(..), WorldCellSyntax(..), WorldCellPlanRequest(..), WorldCellPrepareRequest(..), PlannedCellSlot(..)
  , WorldQueryRequest(..), WorldQueryQuestion(..), WorldPublicQuestion(..), WorldObservationQuery(..)
  , StructuredInspection(..), StructuredNameScope(..), StructuredNameNamespace(..), InspectionProvenance(..)
  , RequestField(..), workerArgv, workerRequestFromArgv )
import Tidepool.TypedSegment (typedSegmentPlanItems, TypedItemPlan(..), TypedItemPlacement(..), TypedItemBody(..))
import Tidepool.GhcPipeline
  ( CompilerScope, PipelineSelection(..), CompilePurpose(..), pprPipelineResult, pprPackageSource, prHscEnv, prWarningDiagnostics, runPipelineSessionSelected
  , scopedCompile, scopedEnsureWorld, scopedReadExactScope, scopedCompileWorldCell, scopedPrepareWorldCellStage, scopedValidateWorldCell
  , completedCompilerWorldStage, compilerPreparedBodies, compilerOriginalProjections, withCompiledWorldStage
  , completedCompilerResult, completedCompilerWorldCompletion, worldCompilerCompletionInputs
  , worldCellExactImports, worldCellTypeInterfaces, worldCellSelectedInterfaces, worldCellSourceSelection, worldCellSources, pprOriginalBindings, pprOriginalReferences
  , heldWorldCellStagePath, heldWorldCellStageTypedSource, heldWorldCellStageOriginal
  , heldWorldCellQuestion, heldWorldCellPlan, heldWorldCellSlots
  , WorldCellRefusal(..), CompilerTransactionFailure(..), emitWorldAcquisitionRejection
  , pprReuseContext, pprModules, pprProductInterfaces, pprFinalizedModules, preparedSegmentProducts, prTargetTcGblEnv
  , preparedExactCompilation, preparedFreshDependencies
  , withResidentCompilerScopes, scopedRunGhc )
import Tidepool.ExecutionSchema qualified as Schema
import Tidepool.ExecutionSchema (SymbolIdentity(..), ProjectedGroup(..), sha256HexText)
import Tidepool.FinalizedModule (finalizedTidyGuts)
import Tidepool.PlannedDeclaration (plannedModule)
import Tidepool.ImportSyntax
  ( CapturedImportSyntax, captureImportSyntax, capturedImportOccurrences
  , matchDriverImports, driverImportOccurrences, importOccurrenceId, importOccurrenceDescriptor
  , describeImport, beginImportRefinement, refinedParsedModule, refinedImportOccurrences
  , ImportLineage(..), importOccurrenceLineage, ImportSyntaxError(..) )
import Tidepool.CheckedCell (captureCheckedSignature, encodeCheckedSignature, encodeCheckedTypeWitness, nativeImportSyntax, nativeParsedModule, unannotatedModule, mapNativeModule)
import Tidepool.CheckedPrefixImports (refineParsedDeclarationImports)
import Tidepool.ImportSyntax.Internal (ImportRefinement(..), mapRefinedImportsM)
import Tidepool.ImportAdmission
  ( compilationScope, compilationSourceSelection
  , writeCheckedExactCompilation, writeRetainedExactCompilation
  , ExactCompilationPublication(..), writeRetainedExactCompilationWithOutputsAndPublication )
import Tidepool.PackageWitness (issuePackageRelation, packageExports, packageProducts, packageRelationEncodings
  , packageProductCount, packageProductBytes
  , observationPackageSource, PackageImportRoot(..), PackageImportEvidence(..), decodeCapturedPackageImports
  , PackageRootSource, packageImportRoot, validatePackageImportRootUsing, offeredPackageInterface)
import Tidepool.PackageWitness (readCompilerPackageBoot, requireObservationPackageEnvironment, captureSupportedPackageProfileWith)
import Tidepool.ArtifactBytes
import Tidepool.CertifiedProducts (captureSelectedPackageWitnesses)
import Tidepool.RequestInputs
import Tidepool.OwnedInputTransport (OriginalInputKind(..), inputImageDigest, inputKindTag)
import Tidepool.OwnedInputTransport qualified as Transport
import Tidepool.Session (SessionScope(..), emptySessionScope, SessionModule(..), SessionModuleKind(..), Generation(..), scaffoldTargetName
  , capturedSessionInterface, capturedSessionInterfaceEvidence)
import Tidepool.Test.GenuineCandidate (FixtureCompilerInput(..), capturedPreparedNames, capturedCertifiedProducts, writeGenuineMetadataScope, writeGenuineCandidateManifestFor, writeGenuineAuthoredDeclarationScope, writeGenuineExecutionScope, writeGenuineExecutionScopeWithContext, writeGenuineMetadataScopeWithContext, writeGenuinePublishedScopeWithContext)
import Tidepool.ModuleCandidates
  ( ModuleCandidate(..), readModuleCandidates, candidateOriginalIdentity
  , candidateCertificatePath, candidateCertificateSha256, candidateCoreDescriptor
  , candidateNativeCensusPath, candidateNativeCensusSha256 )
import Tidepool.NativeOriginalCensus
  ( OriginalNativeCensus, readOriginalNativeCensusWith, nativeCensusOwner
  , nativeCensusCanonicalCertificate )
import Tidepool.Test.CandidateCodec (CandidateCodecCase(..), writeCandidateCodecFixture)
import Tidepool.Test.FixturePacket (PacketProducer(..), completedPacketOutput, newPacketDirectory, runPacketProducer, issueCodecFixturePacket)
import Tidepool.Timing (CompilerTimingOwner(..), CompilerTimingPhase(..), CompilerWorkCount(..), withCompilerTiming, measureCompilerTimingPhase, countCompilerWork, readSummaryTimingEnabled, withValidationTiming, TaskAttempt(..), newTimingRequestIdentity)
import Tidepool.CompilerExecution (compilerExecutionGrant, withCompilerExecutor, runCompilerTasksWithAttempt)
import Tidepool.CompilerProducts (prepareCompilerProjectionContext, prepareOriginalProductsForRoots, retainTypeInterfaceCaptures
  , newPreparedOriginalInterfaceArtifactsWithPrior, writeCertifiedSegmentProducts, withStagedOriginalBindings, StagedProductFailure(..)
  , bindWorldStageInputs, withWorldStageBindings, withWorldStageCompilation, newPreparedWorldInterfaceArtifacts
  , withWorldStageInputs, stageWorldProducts, pendingWorldNative, completeWorldProducts
  , admitCurrentOriginalProducts, preparedCurrentOriginalInventory, currentNativeInventory, currentOriginalGroupMetadata
  , lookupStageGroupMetadata, selectStageGroupMetadata
  , stagedOriginalOutputFiles, publishStagedOriginalProducts, CertifiedOriginalProducts, certifiedOriginalProducts, certifiedSourceOriginals
  , stagedOriginalReference, stagedOriginalBinders, validateStagedPriorHomeGroups, preparedProductInventory, preparedProductIndex)
import Tidepool.ExecutionProjection (omitAbsentArguments, ProjectionContext(..), ProjectionError(..), projectOriginalHomeModuleProducts, indexedHomeModules, preparedModuleProductOutcomes, preparedTopIdentities, preparedTargetReferences)
import System.Mem (performMajorGC)
import System.Mem.Weak qualified as Weak
import System.Mem.StableName (makeStableName)
import Tidepool.ExecutionEncode (prepareProjectedGroupEncoding, moduleProductInput, moduleProductSize, prepareModuleProductEncoding,
  moduleProductBytes, moduleProductDigest, ModuleProductGroups(..), retainModuleProductDonor)
import Tidepool.WorldRowInventory (validateWorldRowSizes, writeWorldRowInventory)
import Tidepool.StageNativeInventory
  ( NativeInventoryError(..), OriginalDemandSeed(..), emptyOriginalExternalDemand
  , originalExternalPackageGlobals, originalExternalPriorHomeGroups, requiredAdmittedOriginalPackageDemand )
import qualified Tidepool.StageNativeInventory.Internal as NativeInventory
import Tidepool.ConstructorIdentity (issuedConstructorIdentity)
import Tidepool.EffectSchema qualified as Effect
import Tidepool.PreparedStg (newPreparedBodyCache, pmModule, pmHomeUnit, pmIdentityResolver, filterPreparedBindings)
import Tidepool.DiagJson (Diag(..), DiagSeverity(DiagError), InputRejection(..), SourceRejection(SourceDiagnostics))
import Tidepool.SessionArtifacts (prepareTypedSegmentSessionBindings, typedSegmentSessionEnvironment
  , typedSegmentSessionGlobals, typedSegmentSessionInterfaces, resolveTypedSegmentBindings
  , resolvedTypedItemOrdinal, resolvedTypedItemBinders, resolvedTypedItemInterface)
import GHC.Unit.Module (moduleName, moduleNameString)
import Codec.CBOR.Term (Term(..), encodeTerm, decodeTerm)
import Codec.CBOR.Read (deserialiseFromBytes)
import Codec.CBOR.Write (toStrictByteString)
import SourceBootCases (admitInspectionScope, counterValues)
import CodecFixtureSupport
  ( CodecImportOwner(..), CertificateCodecFacts(..), readCertificateCodecFacts
  , WorldProductCoverage(..), readUnofferedWorldProducts
  , readCodecTerm, readFragmentBodies, readScopeCodecFixture, scopeCodecField, scopeCodecAcquisition
  , ScopeCodecField(..), ScopeCodecAcquisition(..), replaceScopeCodecAcquisition, scopeCodecTerm )
import SourceBootFixtureSupport (withScratch, withTiming, digest, capturePreparedFixture, captureDiagnostics, captureDiagnosticsWithCounters, capturedDiagnosticCounterValues
  , CapturedDiagnosticCounters, DiagnosticCounterCaptureFailure(..), requireUserError
  , rootedProfileIdentity, withRootedCompilerEnvironment, withQuietStdout)

-- These controls prove syntax correspondence, not source permission. The disk
-- target is invalid Haskell throughout: only GHC's targetContents path can
-- supply the successful driver parse, including its preprocessing locations.
bufferedImportSyntaxBoundaries :: IO ()
bufferedImportSyntaxBoundaries = withTiming $ withScratch $ \work ->
  withResidentCompilerScopes [work] $ \runScope -> runScope (pure ()) $ \compiler -> do
    let first = "import Data.List (sort, nub)"
        second = "import qualified Data.Maybe as Chosen"
        render prefix imports = prefix ++ "module InMemoryImportRoot where\n"
          ++ unlines imports ++ "entry = ()\n"
        baseline = render "" [first,second]
        variations =
          [ baseline
          , render "-- λ 界 before the module\n" [first,second]
          , render "" ["import Data.List\n  (sort,\n   nub)",second]
          , render "" ["{-# LINE 901 \"virtual-import-root.hs\" #-}\n" ++ first,second]
          , render "" [first,first,second]
          ]
        check source = scopedRunGhc compiler $ do
          (captured,parsed) <- bufferedParsedImports work source
          matched <- either (liftIO . fail . show) pure (matchDriverImports captured parsed)
          let before = capturedImportOccurrences captured
              after = driverImportOccurrences matched
          liftIO $ unless (not (null before)
              && map importOccurrenceDescriptor before == map importOccurrenceDescriptor after
              && map importOccurrenceId before == map importOccurrenceId after
              && Set.size (Set.fromList (map importOccurrenceId after)) == length after)
            (fail "buffered driver lost ordered syntax or distinct duplicate occurrence identities")
          pure parsed
    forM_ variations (void . check)
    collision <- check (render ""
      [ "{-# LINE 901 \"same-logical-import.hs\" #-}\n" ++ first
      , "{-# LINE 901 \"same-logical-import.hs\" #-}\n" ++ first
      , second
      ])
    let repeated = [getLocA (ideclName (unLoc declaration))
          | declaration <- hsmodImports (unLoc (pm_parsed_source collision))
          , unLoc (ideclName (unLoc declaration)) == mkModuleName "Data.List"]
    unless (case repeated of
        [left,right] -> sameLogicalImportSpan left right
          && case (getBufSpan left,getBufSpan right) of
            (Strict.Just before,Strict.Just after) -> before /= after
            _ -> False
        _ -> False)
      (fail "LINE duplicate control lacks equal logical and distinct physical driver import spans")
    parsed <- check baseline
    let flags = ms_hspp_opts (pm_mod_summary parsed)
        path = work </> "InMemoryImportRoot.hs"
        refuse label changed = do
          captured <- parseCapturedImports flags path changed
          unless (case matchDriverImports captured parsed of Left _ -> True; Right _ -> False)
            (fail ("driver correspondence accepted " ++ label))
    forM_
      [ ("missing occurrence",render "" [first])
      , ("extra duplicate occurrence",render "" [first,first,second])
      , ("reordered occurrences",render "" [second,first])
      , ("changed import-list order",render "" ["import Data.List (nub, sort)",second])
      , ("changed qualifier",render "" [first,"import Data.Maybe as Chosen"])
      , ("changed alias",render "" [first,"import qualified Data.Maybe as Other"])
      , ("changed hiding selection",render "" ["import Data.List hiding (sort, nub)",second])
      ] (uncurry refuse)
    let extensions = "{-# LANGUAGE PackageImports, ImportQualifiedPost, ExplicitNamespaces #-}\n"
    forM_
      [ ("qualification position","import qualified Data.Maybe as Chosen"
          ,"import Data.Maybe qualified as Chosen")
      , ("package qualifier","import \"base\" Data.Maybe","import Data.Maybe")
      , ("SOURCE flag","import Data.Maybe","import {-# SOURCE #-} Data.Maybe")
      , ("safe flag","import Data.Maybe","import safe Data.Maybe")
      , ("explicit namespace","import Data.Maybe (type Maybe)","import Data.Maybe (Maybe)")
      , ("child order","import Data.Maybe (Maybe(Just, Nothing))"
          ,"import Data.Maybe (Maybe(Nothing, Just))")
      , ("all children","import Data.Maybe (Maybe(..))","import Data.Maybe (Maybe(Just, Nothing))")
      ] $ \(label,original,changed) -> do
        actual <- check (render extensions [original])
        different <- parseCapturedImports (ms_hspp_opts (pm_mod_summary actual)) path
          (render extensions [changed])
        unless (case matchDriverImports different actual of Left _ -> True; Right _ -> False)
          (fail ("driver correspondence erased " ++ label))
    -- Generate complete sequences, including duplicates. Each successful
    -- comparison reaches real GHC preprocessing; mutation captures are DATA
    -- parsed from other source, never manufactured driver or grant values.
    propertyResult <- quickCheckWithResult stdArgs
        { maxSuccess=24, maxSize=6, replay=Just (mkQCGen 749103,0) } $
      forAllShrink (resize 6 (listOf1 (elements [first,second])))
        (filter (not . null) . shrinkList (const [])) $ \imports -> ioProperty $ do
          actual <- check (render "" imports)
          let actualFlags = ms_hspp_opts (pm_mod_summary actual)
          missing <- parseCapturedImports actualFlags path (render "" (tail imports))
          extra <- parseCapturedImports actualFlags path (render "" (head imports:imports))
          pure (length (capturedImportOccurrences missing) == length imports - 1
            && case (matchDriverImports missing actual,matchDriverImports extra actual) of
              (Left _,Left _) -> True
              _ -> False)
    unless (isSuccess propertyResult) (fail "buffered import sequence property failed")

-- beginImportRefinement carries matched syntax DATA into the real refiner; it
-- does not manufacture a Prepared admission or an interface/source grant.
bufferedImportRefinementLineage :: IO ()
bufferedImportRefinementLineage = withTiming $ withScratch $ \work ->
  withResidentCompilerScopes [work] $ \runScope -> runScope (pure ()) $ \compiler -> do
    let source = unlines
          [ "module InMemoryImportRoot where"
          , "import Data.List as Lists (sort, nub)"
          , "import qualified Data.Maybe as Chosen (Maybe(..))"
          , "sort = ()"
          , "map = ()"
          , "entry = ()"
          ]
    (captured,matched,environment) <- scopedRunGhc compiler $ do
      (captured,parsed) <- bufferedParsedImports work source
      liftIO $ unless (xopt ImplicitPrelude (ms_hspp_opts (pm_mod_summary parsed)))
        (fail "synthetic Prelude control requires its actual driver ImplicitPrelude policy")
      matched <- either (liftIO . fail . show) pure (matchDriverImports captured parsed)
      environment <- getSession
      pure (captured,matched,environment)
    let native = unannotatedModule (beginImportRefinement matched)
        original = capturedImportOccurrences captured
    parent <- case original of
      first : _ -> pure first
      _ -> fail "lineage control omitted its actual parent occurrence"
    unchanged <- mapNativeModule pure native
    unless (map importOccurrenceId (refinedImportOccurrences (nativeImportSyntax unchanged))
        == map importOccurrenceId original)
      (fail "import-preserving annotation changed its captured parent identities")
    refined <- refineParsedDeclarationImports environment native
    let occurrences = refinedImportOccurrences (nativeImportSyntax refined)
        imports = hsmodImports (unLoc (pm_parsed_source (nativeParsedModule refined)))
        observations = zip occurrences (map unLoc imports)
        parentId = importOccurrenceId parent
        narrowed = [declaration | (occurrence,declaration) <- observations
          , importOccurrenceLineage occurrence == NarrowedImport parentId]
        qualified = [declaration | (occurrence,declaration) <- observations
          , importOccurrenceLineage occurrence == QualifiedImport parentId]
        synthetic = [(importOccurrenceLineage occurrence,declaration)
          | (occurrence,declaration) <- observations
          , moduleNameString (unLoc (ideclName declaration)) == "Prelude"]
        narrowedNames :: ImportDecl GhcPs -> Maybe [String]
        narrowedNames declaration = case ideclImportList declaration of
          Just (Exactly,entries) -> mapM (\entry -> case unLoc entry of
            IEVar _ wrapped _ -> case unLoc wrapped of
              IEName _ name -> Just (occNameString (rdrNameOcc (unLoc name)))
              _ -> Nothing
            _ -> Nothing) (unLoc entries)
          _ -> Nothing
    unless (length occurrences == length imports
        && Set.size (Set.fromList (map importOccurrenceId occurrences)) == length occurrences
        && case (narrowed,qualified,synthetic) of
          ([unqualified],[clone],[(NarrowedImport preludeRoot,prelude),(QualifiedImport qualifiedRoot,preludeClone)]) ->
            ideclQualified unqualified == NotQualified
              && narrowedNames unqualified == Just ["nub"]
              && ideclQualified clone == QualifiedPre
              && describeImport (clone {ideclQualified=NotQualified})
                == Right (importOccurrenceDescriptor parent)
              && moduleNameString (unLoc (ideclName prelude)) == "Prelude"
              && preludeRoot == qualifiedRoot
              && ideclQualified prelude == NotQualified
              && ideclQualified preludeClone == QualifiedPre
          _ -> False)
      (fail "actual refiner lost narrowed/qualified parent selection or synthetic Prelude lineage")
    repeated <- refineParsedDeclarationImports environment refined
    let observation value = [(importOccurrenceId occurrence,importOccurrenceDescriptor occurrence)
          | occurrence <- refinedImportOccurrences (nativeImportSyntax value)]
    unless (observation repeated == observation refined)
      (fail "repeated local narrowing changed the original selection, occurrence IDs or clone count")
    -- At the lineage owner's own boundary, shrink both existing descendants
    -- again. Their original-selection clones must remain unchanged.
    let narrowAgain occurrence located = pure $
          if ideclQualified (unLoc located) == NotQualified
            && case importOccurrenceLineage occurrence of NarrowedImport _ -> True; _ -> False
          then NarrowUnqualified [] else KeepImport
    smaller <- mapRefinedImportsM narrowAgain (nativeImportSyntax repeated)
    let before = refinedImportOccurrences (nativeImportSyntax repeated)
        after = refinedImportOccurrences smaller
        clones entries = [(importOccurrenceId occurrence,importOccurrenceDescriptor occurrence)
          | occurrence <- entries
          , case importOccurrenceLineage occurrence of QualifiedImport _ -> True; _ -> False]
    unless (map importOccurrenceId before == map importOccurrenceId after
        && clones before == clones after
        && all (\located -> ideclQualified (unLoc located) /= NotQualified
          || case ideclImportList (unLoc located) of
            Just (Exactly,entries) -> null (unLoc entries)
            _ -> False) (hsmodImports (unLoc (pm_parsed_source (refinedParsedModule smaller)))))
      (fail "later narrowing duplicated a clone, changed its selection or widened an unqualified descendant")
    qualifiedIdentity <- case clones after of
      (identity,_) : _ -> pure identity
      [] -> fail "qualified narrowing control has no actual original-selection clone"
    requireUserError "qualified narrowing" (show (RefinementRequiresUnqualified qualifiedIdentity)) $
      mapRefinedImportsM (\_ _ -> pure (NarrowUnqualified [])) smaller
    requireUserError "unregistered import reorder" "RefinementChangedImports" $
      mapNativeModule (\(L location syntax) ->
        pure (L location (syntax {hsmodImports=reverse (hsmodImports syntax)}))) native
    let originalImports = hsmodImports (unLoc (pm_parsed_source (nativeParsedModule native)))
    preservation <- quickCheckWithResult stdArgs
        { maxSuccess=48, maxSize=6, replay=Just (mkQCGen 749104,0) } $
      forAllShrink (frequency [(1,pure [0,1]),(3,resize 6 (listOf (elements [0,1])))])
        (shrinkList (const [])) $ \indices ->
        classify (indices == [0,1]) "unchanged" $
        classify (length indices /= 2) "changed count" $
        classify (indices == [1,0]) "reordered" $ ioProperty $ do
          let transform (L location syntax) = pure (L location
                (syntax {hsmodImports=map (originalImports !!) indices}))
          if indices == [0,1]
            then void (mapNativeModule transform native)
            else requireUserError "unregistered generated import sequence" "RefinementChangedImports"
              (mapNativeModule transform native)
          pure True
    unless (isSuccess preservation) (fail "import-preserving refinement property failed")

bufferedParsedImports :: FilePath -> String -> Ghc (CapturedImportSyntax,ParsedModule)
bufferedParsedImports work source = do
  let path = work </> "InMemoryImportRoot.hs"
      diskTrap = "this is not a Haskell module: disk source must not be parsed\n"
  liftIO (writeFile path diskTrap)
  modified <- liftIO (getModificationTime path)
  target <- guessTarget path Nothing Nothing
  setTargets [target {targetContents=Just (stringToStringBuffer source,modified)}]
  graph <- depanal [] False
  summary <- case [summary | ModuleNode _ summary <- mgModSummaries' graph
      , ms_mod_name summary == mkModuleName "InMemoryImportRoot"] of
    [value] -> pure value
    _ -> liftIO (fail "in-memory import target has no unique actual GHC summary")
  parsed <- parseModule summary
  liftIO (assertDriverImportSpans parsed)
  captured <- liftIO (parseCapturedImports (ms_hspp_opts summary) path source)
  unchanged <- liftIO (readFile path)
  liftIO $ unless (unchanged == diskTrap)
    (fail "in-memory import control replaced its invalid disk discriminator")
  pure (captured,parsed)

-- The full parser and summary parser consume the same preprocessed buffer.
-- Matching logical coordinates alone cannot distinguish a LINE duplicate.
assertDriverImportSpans :: ParsedModule -> IO ()
assertDriverImportSpans parsed =
  forM_ (hsmodImports (unLoc (pm_parsed_source parsed))) $ \located -> do
    let declaration = unLoc located
        driverName = ideclName declaration
        driverSpan = getLocA driverName
        summary = pm_mod_summary parsed
        consumed = if ideclSource declaration == IsBoot then ms_srcimps summary else ms_textual_imps summary
        matching = [name | (_,name) <- consumed, unLoc name == unLoc driverName
          , sameLogicalImportSpan (getLoc name) driverSpan
          , case (getBufSpan (getLoc name),getBufSpan driverSpan) of
              (Strict.Just before,Strict.Just after) -> before == after
              _ -> False]
    unless (length matching == 1)
      (fail "actual driver import lacks one summary occurrence with the same present physical span")

sameLogicalImportSpan :: SrcSpan -> SrcSpan -> Bool
sameLogicalImportSpan (RealSrcSpan left _) (RealSrcSpan right _) = left == right
sameLogicalImportSpan _ _ = False

parseCapturedImports :: DynFlags -> FilePath -> String -> IO CapturedImportSyntax
parseCapturedImports flags path source =
  case unP Parser.parseModule (initParserState (initParserOpts flags)
      (stringToStringBuffer source) (mkRealSrcLoc (mkFastString path) 1 1)) of
    PFailed _ -> fail "import correspondence control contains invalid raw syntax"
    POk _ parsed -> either (fail . show) pure (captureImportSyntax parsed)

foreign import ccall unsafe "memfd_create" createArena :: CString -> CUInt -> IO CInt
foreign import ccall unsafe "fcntl" sealArena :: CInt -> CInt -> CInt -> IO CInt

withSealedInputBytes :: BS.ByteString -> (FilePath -> IO a) -> IO a
withSealedInputBytes bytes action = bracket (acquireSealedInputBytes bytes) (hClose . fst) (action . snd)

acquireSealedInputBytes :: BS.ByteString -> IO (Handle,FilePath)
acquireSealedInputBytes = acquireInputBytes True

acquireInputBytes :: Bool -> BS.ByteString -> IO (Handle,FilePath)
acquireInputBytes seal bytes = do
  raw <- withCString "tidepool-artifact-byte-test" (\name -> createArena name 3)
  when (raw < 0) (fail "memfd_create failed")
  handle <- bracketOnError (pure (Fd raw)) closeFd fdToHandle
  (do BS.hPut handle bytes
      hFlush handle
      when seal $ do
        result <- sealArena raw 1033 15
        unless (result == 0) (fail "owned fixture arena sealing failed")
      pid <- getProcessID
      pure (handle,"/proc/" ++ show pid ++ "/fd/" ++ show raw))
    `onException` hClose handle

-- Exercise the production cold reader against real sealed Linux arenas. The
-- logical artifact path is absent throughout; it never becomes a read source.
ownedArenaRangeReads :: IO ()
ownedArenaRangeReads = withScratch $ \work -> do
  let bytes = BS.pack [10,20,30]
      backing = BS.pack [90,91] <> bytes <> BS.pack [92,93]
      acquire seal = acquireInputBytes seal backing
      release (handle,_) = hClose handle
      reference endpoint path sha count extent offset = do
        transport <- either fail pure (ownedArenaRange endpoint extent offset)
        pure (OriginalInputReference path sha count [work </> "missing-producer-origin"] transport)
      refused action = do
        result <- try action :: IO (Either IOException RequestOriginalInputs)
        unless (either (const True) (const False) result) (fail "invalid owned arena input was accepted")
  bracket (acquire True) release $ \(_,endpoint) -> do
    selected <- reference endpoint (work </> "missing-logical-artifact") (digest bytes) 3 7 2
    cold <- continueRequestInputs emptyCapturedOriginalContent [selected]
    actual <- capturedRequestInput cold (originalInputPath selected) (digest bytes)
    unless (actual == bytes && requestInputBytes cold == 3) (fail "cold arena range capture differs")
    -- These receiving aliases deliberately contain valid readable bytes. A
    -- missing continued part must refuse rather than acquire any trap file.
    forM_ ["interface.hi", "packages", "certificate", "core", "native", "census", "execution-graph"] $ \name -> do
      let trap = work </> name
      BS.writeFile trap bytes
      attempted <- try (withCapturedRequestInputTokens cold $ \reader -> reader trap 3)
        :: IO (Either IOException (ArtifactBytes,RequestOriginalInputs))
      unless (either (const True) (const False) attempted)
        (fail ("continued input used a readable trap file: " ++ name))
      unchanged <- BS.readFile trap
      unless (unchanged == bytes && requestInputBytes cold == 3)
        (fail "refused continued input changed its prior owner or trap")
    (strictBody,_) <- withCapturedRequestInputTokens cold $ \reader ->
      reader (originalInputPath selected) 3
    unless (artifactBytes strictBody == bytes) (fail "strict continued reader lost its sealed part")
    overBound <- try (withCapturedRequestInputTokens cold $ \reader ->
      reader (originalInputPath selected) 2)
      :: IO (Either IOException (ArtifactBytes,RequestOriginalInputs))
    unless (either (const True) (const False) overBound)
      (fail "strict continued reader ignored its consumer bound")
    retained <- either fail pure (selectedOriginalContent [selected] cold)
    badSha <- reference endpoint (work </> "bad-sha") (digest (BS.singleton 0)) 3 7 2
    badLength <- reference endpoint (work </> "bad-length") (digest bytes) 2 7 2
    badExtent <- reference endpoint (work </> "bad-extent") (digest bytes) 3 8 2
    badRange <- reference endpoint (work </> "bad-range") (digest bytes) 3 7 6
    forM_ [badSha,badLength,badExtent,badRange] $ \bad -> refused (continueRequestInputs emptyCapturedOriginalContent [bad])
    refused (continueRequestInputs retained [badRange])
    second <- reference endpoint (work </> "another-logical-artifact") (digest bytes) 3 7 2
    shared <- continueRequestInputs emptyCapturedOriginalContent [selected,second]
    firstBody <- capturedRequestInputToken shared (originalInputPath selected) (digest bytes)
    secondBody <- capturedRequestInputToken shared (originalInputPath second) (digest bytes)
    let (firstOwner,_,_) = BSI.toForeignPtr (artifactBytes firstBody)
        (secondOwner,_,_) = BSI.toForeignPtr (artifactBytes secondBody)
    unless (firstOwner == secondOwner && requestInputBytes shared == 6)
      (fail "equal cold arena ranges copied bodies or lost per-path allowance")
    withFixtureEnvironment "TIDEPOOL_REQUEST_CAPTURE_BYTES" "3" $
      refused (continueRequestInputs retained [selected,second])
    replacement <- continueRequestInputs emptyCapturedOriginalContent [selected]
    replacementBytes <- capturedRequestInput replacement (originalInputPath selected) (digest bytes)
    unless (replacementBytes == bytes) (fail "fresh worker owner could not rehydrate a live arena")
  bracket (acquire False) release $ \(_,endpoint) -> do
    selected <- reference endpoint (work </> "unsealed") (digest bytes) 3 7 2
    before <- listDirectory "/proc/self/fd"
    forM_ [1..20 :: Int] $ \_ -> refused (continueRequestInputs emptyCapturedOriginalContent [selected])
    after <- listDirectory "/proc/self/fd"
    unless (length before == length after) (fail "failed arena reads retained file descriptors")

-- The byte primitive has content identity only. Admission and budgets remain
-- the responsibility of RequestOriginalInputs, including empty bodies.
artifactByteOwnership :: IO ()
artifactByteOwnership = do
  let check bytes =
        let body = captureArtifactBytes bytes
        in artifactBytes body == bytes
          && artifactLength body == BS.length bytes
          && artifactSha256 body == digest bytes
          && BS.length (artifactDigestBytes body) == 32
          && checkArtifactSeal (digest bytes) body == Right ()
          && checkArtifactSeal "wrong" body /= Right ()
          && body == captureArtifactBytes bytes
  result <- quickCheckWithResult stdArgs {maxSuccess=180, replay=Just (mkQCGen 771208,0)}
    (\bytes -> check (BS.pack bytes))
  unless (isSuccess result) (fail "artifact byte identity property failed")
  unless (check BS.empty) (fail "empty encoded byte body lost content identity")
  let source = BS.pack [0..255]
      body = captureArtifactBytes source
      same = artifactBytes body
      (sourceOwner,_,_) = BSI.toForeignPtr source
      (bodyOwner,_,_) = BSI.toForeignPtr same
  unless (sourceOwner == bodyOwner) (fail "artifact byte capture copied its strict body")

-- A cold transfer and a relocated held request must agree byte for byte.
-- Keep alias order different from lexical order and place the target at
-- different positions in the source and module tables.
worldDependencyEvidenceHistory :: IO ()
worldDependencyEvidenceHistory = withScratch $ \scratch -> do
  work <- canonicalizePath scratch
  owner <- newExactInputOwner
  let supportBytes = "module A where\n"
      sourceBytes = "module Target where\nimport A\n"
      domain = SHA.hash "source domain"
      support path = DependencySource path (digest supportBytes)
      source path = DependencySource path (digest sourceBytes)
      qualifier = DependencyThisUnit "main"
      node path = DependencyModule "main" "A" False path [] ProductInterfaceOnly
      target path selected = DependencyModule "main" "Target" False path
        [DependencyImport qualifier "A" False (Just selected)] ProductReady
      decision selected candidates = DependencyResolution qualifier "A" False (Just selected) candidates
      resolutions = [decision "1/A.hs" []]
      expected = encodeDependencyEvidence (DependencyEvidence False False [support "1/A.hs"]
        resolutions ["Prelude"] [node "1/A.hs"])
      expectedTarget = encodeDependencyEvidence (DependencyEvidence False False [source "@generated-source"]
        [] [] [target "@generated-source" "1/A.hs"])
      expectedDescriptor = TList [TString "TPCWDEPS2",TBytes (SHA.hash expected),TInt (BS.length expected),
        TInt 1,TInt 0,TBytes expectedTarget,TBytes domain]
      aliases directory = [directory </> "z",directory </> "a"]
      fixture name = do
        let directory = work </> name
            roots = aliases directory
            selected = directory </> "a" </> "A.hs"
            generated = directory </> "Target.hs"
        createDirectory directory
        mapM_ createDirectory roots
        BS.writeFile selected supportBytes
        BS.writeFile generated sourceBytes
        BS.writeFile (directory </> "z" </> "Target.hs") sourceBytes
        let facts = DependencyEvidence False False [support selected,source generated]
              [decision selected []] ["Prelude"] [target generated selected,node selected]
            issue hit offers = writeWorldDependencyEvidence
              (\key fresh -> do
                result@(actual,_) <- reuseWorldDependencyEncoding (Just owner) key
                  (if hit then error "re-encoded a held World dependency base" else fresh)
                unless (hit == actual) (fail "unexpected World dependency base retention decision")
                pure result)
              offers directory domain roots (generated,SHA.hash sourceBytes)
        pure (issue,facts,selected,directory)
  (cold,initial,initialSource,first) <- fixture "initial"
  (descriptor,(path,transfer)) <- cold False mempty initial
  actual <- BS.readFile path
  decoded <- readCodecTerm (first </> "dependencies.cbor")
  unless (decoded == expectedDescriptor && not (deliveredByHost transfer)
      && actual == expected && path == first </> (digest expected ++ ".dependencies.cbor"))
    (fail "World dependency descriptor lost its source domain, insertion positions or root-relative rows")
  (warm,moved,selected,second) <- fixture "relocated"
  -- Exercise both bodies in the same owner. A selected Original, even one
  -- with identical bytes to the generated target, must name an actual slot.
  let claims = [(("main","A"),digest "cert A",digest "iface A",digest supportBytes)
               ,(("main","Target"),digest "cert Target",digest "iface Target",digest sourceBytes)]
      otherClaims = [(key,digest (BS8.pack cert),iface,sha) | (key,cert,iface,sha) <- claims]
      claimTerms rows = TList [TList (map (TString . T.pack) [unit,name,cert,iface,sha])
        | ((unit,name),cert,iface,sha) <- rows]
      selectionEvidence leaf entry rows = DependencyEvidence True True [support leaf,source entry]
        rows ["Prelude"] [target entry leaf,node leaf]
      captured directory leaf facts = SourceSelectedOriginals claims
        (selectionEvidence leaf (directory </> "z" </> "Target.hs") (dependencyResolutions facts))
      before = captured first initialSource initial
      after = captured second selected moved
      selectionBody = encodeDependencyEvidence (selectionEvidence "1/A.hs" "0/Target.hs" resolutions)
      selectionFile directory = directory </> (digest selectionBody ++ ".selected.cbor")
      selectionReceipt scope rows = TList [claimTerms rows,TList [TString "TPCWSELECT2",TBytes (SHA.hash selectionBody),
        TInt (BS.length selectionBody),TBytes scope]]
      selectionSize = fromIntegral (BS.length selectionBody)
      selectionOffer = Set.singleton (SHA.hash selectionBody,selectionSize)
      issueSelection directory scope offers selection = do
        (encoded,writes) <- writeWorldSourceSelection (Just owner) offers directory scope (aliases directory) selection
        receipt <- worldFixtureTerm (toStrictByteString encoded)
        seals <- either fail pure (freshOutputSealsFromWrites [] (maybe [] pure writes))
        let storage = BSI.toForeignPtr . artifactBytes . deliveredBody . snd <$> writes
        pure ((receipt,freshOutputSealFacts seals),storage)
  search <- captureDependencySearchPath (aliases second)
  let paths = dependencyCandidates search "A" False (Just selected)
      physical = moved {dependencyResolutions=[decision selected paths]}
      exactSelection = captured second selected physical
  exact <- worldFixtureTerm (toStrictByteString (encodeSourceSelectedOriginals (Just exactSelection)))
  unless (exact == TList [claimTerms claims,TString (TE.decodeUtf8 (encodeDependencyEvidence (selectedOriginalEvidence exactSelection)))])
    (fail "exact source selection lost its physical evidence")
  emptySelection <- issueSelection first domain mempty Nothing
  unless (emptySelection == ((TList [TList [],TNull],[]),Nothing)) (fail "empty World selection issued evidence")
  (_,baseCharge,_) <- moduleRowRetention owner
  (issued,storage) <- issueSelection first domain mempty (Just before)
  (_,combinedCharge,_) <- moduleRowRetention owner
  selectedBytes <- BS.readFile (selectionFile first)
  unless (issued == (selectionReceipt domain claims,[(selectionFile first,(SHA.hash selectionBody,Nothing))])
      && selectedBytes == selectionBody && combinedCharge > baseCharge + toInteger selectionSize)
    (fail "selected evidence lost claims, ordered slots, output seal or independent retention charge")
  forM_ [(domain,claims),(SHA.hash "another domain",claims),(domain,otherClaims)] $ \(scope,rows) -> do
    (held,reused) <- issueSelection second scope selectionOffer (Just (after {selectedOriginalRows=rows}))
    written <- doesFileExist (selectionFile second)
    unless (held == (selectionReceipt scope rows,[(selectionFile second,(SHA.hash selectionBody,Just selectionSize))])
        && storage == reused && not written)
      (fail "relocated selection rebuilt its body or lost its current claims or domain")
  let incomplete = (selectedOriginalEvidence after) {dependencySelectionComplete=False}
      outside = moved {dependencyCacheSafe=True,dependencySelectionComplete=True}
  requireUserError "incomplete selection" "World source selection lacks complete dependency evidence"
    (issueSelection second domain selectionOffer (Just (SourceSelectedOriginals claims incomplete)))
  requireUserError "generated selected Original" "World dependency path leaves the captured source roots"
    (issueSelection second domain selectionOffer (Just (SourceSelectedOriginals claims outside)))
  let negative = second </> "z" </> "A.hs"
      generated = second </> "Target.hs"
      namespace seal extra = either fail pure $ WorldSources.worldSources seal
        [(second </> "z", Map.insert "Target.hs" sourceBytes extra)
        ,(second </> "a", Map.singleton "A.hs" supportBytes)]
  sources <- namespace domain Map.empty
  earlier <- namespace (SHA.hash "shadow domain") (Map.singleton "A.hs" supportBytes)
  let verifySelection capture = do
        WorldSources.verifySources capture (dependencySources (selectedOriginalEvidence after))
        WorldSources.verifyResolutions capture (dependencyResolutions (selectedOriginalEvidence after))
  BS.writeFile negative supportBytes
  shadowed <- revalidateSourceSelectedOriginals exactSelection
  unless (verifySelection sources == Right ()
      && verifySelection earlier == Left (WorldSources.ChangedResolution "A" (Just selected) (Just negative)))
    (fail "implicit World search lost the captured earlier candidate")
  removeFile negative
  restored <- revalidateSourceSelectedOriginals exactSelection
  unless (not shadowed && restored) (fail "exact selection lost the earlier physical negative candidate")
  let offer = Set.singleton (SHA.hash actual,fromIntegral (BS.length actual))
  (again,(heldPath,delivery)) <- warm True offer moved
  exists <- doesFileExist heldPath
  unless (again == descriptor && deliveredByHost delivery && not exists)
    (fail "relocated World changed the descriptor or wrote an offered base")
  requireUserError "physical World search" "World resolution carries physical search candidates"
    (warm True offer physical)
  requireUserError "physical World selection" "World resolution carries physical search candidates"
    (issueSelection second domain selectionOffer (Just exactSelection))
  requireUserError "unknown edge leaves capture" "World dependency path leaves the captured source roots"
    (warm True offer moved {dependencyModules=[target generated (selected ++ "/../A.hs"),node selected]})
  requireUserError "duplicate generated target" "World dependencies lack a unique generated target"
    (warm True offer moved {dependencyModules=dependencyModules moved ++ dependencyModules moved})
  let changed = moved {dependencyResolutions=dependencyResolutions moved ++
        [DependencyResolution (DependencyOtherUnit "base") "Prelude" False Nothing []]}
  ((changedReceipt,changedFiles),replaced) <- issueSelection second domain selectionOffer (Just (captured second selected changed))
  unless (changedReceipt /= selectionReceipt domain claims && [Nothing] == map (snd . snd) changedFiles && replaced /= storage)
    (fail "changed selection inherited an offered dependency body")
  (different,(_,reordered)) <- warm False offer changed
  unless (different /= descriptor && not (deliveredByHost reordered))
    (fail "changed resolutions inherited a prior dependency body")
  (_,used,limit) <- moduleRowRetention owner
  unless (used > toInteger (BS.length expected) && used <= limit)
    (fail "retention charge omitted the World dependency key or exceeded its allowance")
  commitWorldInputRetention owner emptyWorldPayloads limit (pure ())
  cleared <- moduleRowRetention owner
  unless (cleared == (0,0,0)) (fail "World backing did not displace dependency encoding")
  void (warm False offer changed)
  Just checked <- WorldSources.verifyStageSources sources WorldSources.FileStage (source generated) (dependencySources moved)
  BS.writeFile selected "changed"
  unchanged <- WorldSources.recheckGeneratedSource checked
  BS.writeFile generated "changed"
  tampered <- WorldSources.recheckGeneratedSource checked
  unless (unchanged && not tampered)
    (fail "World source checks confused captured support with the physical target")
  files <- listDirectory second
  when ("dependencies.json" `elem` files) (fail "World delivery wrote a second dependency inventory")

-- Compare structural equality with the UTF-8 wire relation on scalar-text
-- pairs. Single-field changes keep unrelated fields equal, so a forgotten
-- field cannot hide behind another difference between arbitrary records.
sourceEvidenceEquality :: IO ()
sourceEvidenceEquality = do
  result <- quickCheckWithResult stdArgs {maxSuccess=1200,maxSize=8,replay=Just (mkQCGen 20261030,0)} $
    forAllShrink generateCase shrink $ \(tokens,choice,productIndex,qualifierIndex,flags) ->
      let token index = (tokens ++ repeat "") !! index ++ "#" ++ show index
          changed value = value ++ "\NUL\"\\λ"
          products = [ProductReady,ProductBoot,ProductInterfaceOnly,ProductMissingInterface,ProductProjectionRejected]
          product' = products !! productIndex
          qualifier = [DependencyUnqualified,DependencyThisUnit (token 0),DependencyOtherUnit (token 0)] !! qualifierIndex
          anotherQualifier = case qualifier of
            DependencyUnqualified -> DependencyThisUnit (token 0)
            DependencyThisUnit _ -> DependencyOtherUnit (token 0)
            DependencyOtherUnit _ -> DependencyUnqualified
          optional Nothing = Just (token 1)
          optional (Just _) = Nothing
          first edit (value:rest) = edit value : rest
          first _ [] = []
          makeEvidence offset = DependencyEvidence (fst flags) (snd flags)
            [DependencySource (token offset) (token (offset+1)),DependencySource (token (offset+2)) (token (offset+3))]
            [DependencyResolution qualifier (token (offset+4)) False
              (if fst flags then Just (token (offset+5)) else Nothing) (map LiteralCandidate [token (offset+5),token (offset+6)])
            ,DependencyResolution anotherQualifier (token (offset+7)) True (Just (token (offset+8)))
              (map LiteralCandidate [token (offset+9),token (offset+8)])]
            [token (offset+10),token (offset+11)]
            [DependencyModule (token (offset+12)) (token (offset+13)) False (token offset)
              [DependencyImport qualifier (token (offset+4)) False (if snd flags then Just (token (offset+5)) else Nothing)
              ,DependencyImport anotherQualifier (token (offset+7)) True (Just (token (offset+8)))] product'
            ,DependencyModule (token (offset+14)) (token (offset+15)) True (token (offset+2)) [] ProductBoot]
          evidence = makeEvidence 0
          rows = [((token 0,token 1),token 2,token 3,token 4),((token 5,token 6),token 7,token 8,token 9)]
          selected = SourceSelectedOriginals rows evidence
          empty = SourceSelectedOriginals [] (DependencyEvidence False False [] [] [] [])
          source edit = evidence {dependencySources=first edit (dependencySources evidence)}
          resolution edit = evidence {dependencyResolutions=first edit (dependencyResolutions evidence)}
          node edit = evidence {dependencyModules=first edit (dependencyModules evidence)}
          edge edit = node (\value -> value {dependencyModuleImports=first edit (dependencyModuleImports value)})
          evidenceChanges =
            [("cache_safe",evidence {dependencyCacheSafe=not (dependencyCacheSafe evidence)})
            ,("selection_complete",evidence {dependencySelectionComplete=not (dependencySelectionComplete evidence)})
            ,("sources_empty",evidence {dependencySources=[]})
            ,("source_path",source (\value -> value {dependencySourcePath=changed (dependencySourcePath value)}))
            ,("source_sha",source (\value -> value {dependencySourceSha256=changed (dependencySourceSha256 value)}))
            ,("source_order",evidence {dependencySources=reverse (dependencySources evidence)})
            ,("source_duplicate",evidence {dependencySources=dependencySources evidence ++ dependencySources evidence})
            ,("resolutions_empty",evidence {dependencyResolutions=[]})
            ,("resolution_qualifier",resolution (\value -> value {dependencyResolutionQualifier=anotherQualifier}))
            ,("resolution_module",resolution (\value -> value {dependencyResolutionModule=changed (dependencyResolutionModule value)}))
            ,("resolution_boot",resolution (\value -> value {dependencyResolutionBoot=not (dependencyResolutionBoot value)}))
            ,("resolution_selected",resolution (\value -> value {dependencyResolutionSelected=optional (dependencyResolutionSelected value)}))
            ,("resolution_candidates",resolution (\value -> value {dependencyResolutionPaths=[]}))
            ,("candidate_order",resolution (\value -> value {dependencyResolutionPaths=reverse (dependencyResolutionPaths value)}))
            ,("candidate_duplicate",resolution (\value -> value {dependencyResolutionPaths=dependencyResolutionPaths value ++ dependencyResolutionPaths value}))
            ,("resolution_order",evidence {dependencyResolutions=reverse (dependencyResolutions evidence)})
            ,("resolution_duplicate",evidence {dependencyResolutions=dependencyResolutions evidence ++ dependencyResolutions evidence})
            ,("packages_empty",evidence {dependencyPackages=[]})
            ,("package_value",evidence {dependencyPackages=first changed (dependencyPackages evidence)})
            ,("package_order",evidence {dependencyPackages=reverse (dependencyPackages evidence)})
            ,("package_duplicate",evidence {dependencyPackages=dependencyPackages evidence ++ dependencyPackages evidence})
            ,("modules_empty",evidence {dependencyModules=[]})
            ,("module_unit",node (\value -> value {dependencyModuleUnit=changed (dependencyModuleUnit value)}))
            ,("module_name",node (\value -> value {dependencyModuleName=changed (dependencyModuleName value)}))
            ,("module_boot",node (\value -> value {dependencyModuleBoot=not (dependencyModuleBoot value)}))
            ,("module_source",node (\value -> value {dependencyModuleSource=changed (dependencyModuleSource value)}))
            ,("module_imports",node (\value -> value {dependencyModuleImports=[]}))
            ,("module_product",node (\value -> value {dependencyModuleProduct=products !! ((productIndex+1) `mod` length products)}))
            ,("import_qualifier",edge (\value -> value {dependencyImportQualifier=anotherQualifier}))
            ,("import_name",edge (\value -> value {dependencyImportName=changed (dependencyImportName value)}))
            ,("import_boot",edge (\value -> value {dependencyImportBoot=not (dependencyImportBoot value)}))
            ,("import_selected",edge (\value -> value {dependencyImportSelected=optional (dependencyImportSelected value)}))
            ,("import_order",node (\value -> value {dependencyModuleImports=reverse (dependencyModuleImports value)}))
            ,("import_duplicate",node (\value -> value {dependencyModuleImports=dependencyModuleImports value ++ dependencyModuleImports value}))
            ,("module_order",evidence {dependencyModules=reverse (dependencyModules evidence)})
            ,("module_duplicate",evidence {dependencyModules=dependencyModules evidence ++ dependencyModules evidence})]
          rowChanges =
            [("rows_empty",[])
            ,("row_unit",first (\((unit,name),certificate,interfaceSha,sourceSha) -> ((changed unit,name),certificate,interfaceSha,sourceSha)) rows)
            ,("row_module",first (\((unit,name),certificate,interfaceSha,sourceSha) -> ((unit,changed name),certificate,interfaceSha,sourceSha)) rows)
            ,("row_certificate",first (\(owner,certificate,interfaceSha,sourceSha) -> (owner,changed certificate,interfaceSha,sourceSha)) rows)
            ,("row_interface",first (\(owner,certificate,interfaceSha,sourceSha) -> (owner,certificate,changed interfaceSha,sourceSha)) rows)
            ,("row_source",first (\(owner,certificate,interfaceSha,sourceSha) -> (owner,certificate,interfaceSha,changed sourceSha)) rows)
            ,("row_order",reverse rows)
            ,("row_duplicate",rows ++ rows)]
          pairs = [("equal",selected,selected),("empty",empty,empty)
                  ,("independent",selected,SourceSelectedOriginals rows (makeEvidence 16))]
            ++ [(caseName,selected,SourceSelectedOriginals rows other) | (caseName,other) <- evidenceChanges]
            ++ [(caseName,selected,SourceSelectedOriginals other evidence) | (caseName,other) <- rowChanges]
          (caseName,left,right) = pairs !! (choice `mod` length pairs)
          leftEvidence = selectedOriginalEvidence left
          rightEvidence = selectedOriginalEvidence right
          wireEqual = encodeDependencyEvidence leftEvidence == encodeDependencyEvidence rightEvidence
          selectedWireEqual = selectedOriginalRows left == selectedOriginalRows right && wireEqual
          observedTokens = if caseName == "empty" then [] else
            if caseName == "independent" then tokens else take 16 tokens
          coverage property' = foldr (\(name,_,_) -> cover 0.2 (caseName == name) name) property' pairs
      in checkCoverage $ coverage $
        cover 5 (left == right) "equal pairs" $
        cover 5 (any (any (`elem` escapedCharacters)) observedTokens) "escaped text" $
        cover 5 (any (any (> '\x7f')) observedTokens) "Unicode text" $
        cover 10 (fst flags) "selected resolution" $
        cover 10 (not (fst flags)) "unselected resolution" $
        cover 10 (snd flags) "selected import" $
        cover 10 (not (snd flags)) "unselected import" $
        foldr (\index -> cover 5 (productIndex == index) ("product " ++ show index))
          (foldr (\index -> cover 10 (qualifierIndex == index) ("qualifier " ++ show index))
            (counterexample caseName $ conjoin
              [ (leftEvidence == rightEvidence) === wireEqual
              , (left == right) === selectedWireEqual
              , property (caseName `elem` ["equal","empty","independent"] || not selectedWireEqual)
              ]) [0..2]) [0..4]
  unless (isSuccess result) (fail "structural equality differs from the wire relation on scalar text")
  let surrogate = DependencyEvidence True True [] [] ["\xd800"] []
      replacement = surrogate {dependencyPackages=["\xfffd"]}
  unless (surrogate /= replacement && encodeDependencyEvidence surrogate == encodeDependencyEvidence replacement)
    (fail "UTF-8 replacement concealed a distinct in-memory dependency")
  where
    escapedCharacters :: String
    escapedCharacters = "\NUL\"\\\n\r\t"
    generateCase :: Gen ([String],Int,Int,Int,(Bool,Bool))
    generateCase = (,,,,)
      <$> vectorOf 32 (resize 6 (listOf (frequency
        [(6,chooseEnum ('a','z')),(1,elements escapedCharacters),(1,elements "λ中🙂")])))
      <*> frequency [(2,pure 0),(1,pure 1),(17,chooseInt (2,10000))]
      <*> chooseInt (0,4) <*> chooseInt (0,2) <*> arbitrary

-- The genuine issuer owns semantic selection and certificates. This test
-- adapts only its file transport to a live sealed arena in the consuming process;
-- the production parser validates the complete receiving projection again.
ownedFixtureScope :: IORef [Handle] -> FilePath -> IO FilePath
ownedFixtureScope handles path = do
  (scope,fixture) <- readScopeCodecFixture path
  unless (scopeCodecAcquisition fixture == Just FreshCodecInputs)
    (fail "owned transport fixture requires the independent file-only issuer")
  let producer = scopeProducerSha256 scope
      ifaceParts = Map.fromListWith (++)
        [((exactUnit iface,exactModule iface),[(InputInterface,exactPath iface,exactSha256 iface),
          (InputPackages,packages,packageSha)]) | (iface,packages,packageSha) <- scopeInterfaces scope]
      certificateParts = Map.map (\proof ->
        [(InputCertificate,canonicalCertificatePath proof,canonicalCertificateSha256 proof)]
          ++ [(InputCore,canonicalCorePath core,canonicalCoreSha256 core)
            | core <- maybe [] pure (canonicalCoreArtifact proof)]) (scopeModuleInterfaceProofs scope)
  nativeParts <- case scopeCodecField ScopeCodecNativeProducts fixture of
    TList rows -> Map.fromListWith (++) <$> forM rows (\row -> case row of
      TList [TString unit,TString name,_,_,_,_,_,TList [TString censusPath,TString censusSha],_,_,TBytes _] -> do
        let key = (T.unpack unit,T.unpack name)
        product' <- maybe (fail "issued native census lacks its admitted product") pure
          (Map.lookup key (Map.fromList [((originalUnit value,originalModule value),value)
            | value <- scopeProducts scope]))
        pure (key,[(InputNative,originalProductPath product',originalProductSha256 product'),
          (InputCensus,T.unpack censusPath,T.unpack censusSha)])
      _ -> fail "issued native selection has another row shape")
    _ -> fail "issued native selection has another inventory shape"
  graphParts <- case scopeCodecField ScopeCodecExecution fixture of
    TNull -> pure Map.empty
    TList [TList descriptors,TList references] -> do
      let byDigest = Map.fromList [(sha,T.unpack graphPath) | TList [TString sha,TString graphPath] <- descriptors]
      Map.fromListWith (++) <$> forM references (\reference -> case reference of
        TList [TString unit,TString name,_,_,_,TString sha] -> case Map.lookup sha byDigest of
          Just graphPath -> pure ((T.unpack unit,T.unpack name),[(InputGraph,graphPath,T.unpack sha)])
          Nothing -> fail "issued graph selection lacks its descriptor"
        _ -> fail "issued graph selection has another reference shape")
    _ -> fail "issued graph selection has another parcel shape"
  let owners = Map.unionsWith (++) [ifaceParts,certificateParts,nativeParts,graphParts]
  bodies <- forM (Set.toAscList (Set.fromList (concat (Map.elems owners)))) $ \(_,input,sha) -> do
    bytes <- BS.readFile input
    unless (digest bytes == sha && not (BS.null bytes)) (fail ("issued fixture bytes differ from their original seal: " ++ input ++ " expected=" ++ sha ++ " actual=" ++ digest bytes))
    pure (input,(sha,bytes))
  let allBodies = Map.fromList bodies
      (extent,ranges) = foldl (\(offset,parts) (input,(_,bytes)) ->
        (offset + BS.length bytes,Map.insert input (offset,BS.length bytes) parts))
        (0,Map.empty) (Map.toAscList allBodies)
  (handle,endpoint) <- acquireSealedInputBytes (BS.concat [bytes | (_,(_,bytes)) <- Map.toAscList allBodies])
  modifyIORef' handles (handle:)
  transport <- either fail pure (ownedArenaRange endpoint (toInteger extent) 0)
  let text = TString . T.pack
      part owner = forM (sortOn (\(kind,_,sha) -> (kind,sha)) owner) $ \(kind,input,sha) -> do
        let (offset,size) = ranges Map.! input
        selectedRange <- either fail pure (ownedArenaRange endpoint (toInteger extent) (toInteger offset))
        pure (kind,OriginalInputReference input sha size [] selectedRange,offset)
  images <- forM (Map.toAscList owners) $ \(key@(unit,name),parts) -> do
    selected <- part parts
    let references = [(kind,reference) | (kind,reference,_) <- selected]
        emit (kind,reference,offset) = TList [text (inputKindTag kind),text (originalInputPath reference),
          text (originalInputSha256 reference),TInt (originalInputLength reference),TList [],TList [TInt 0,TInt offset]]
    pure (TList [text producer,text unit,text name,text (inputImageDigest producer key references),TList (map emit selected)])
  -- Exercise the real cold range reader before publishing the adapted frame.
  probe <- continueRequestInputs emptyCapturedOriginalContent
    [OriginalInputReference endpoint (digest (BS.concat [bytes | (_,(_,bytes)) <- Map.toAscList allBodies])) extent [] transport]
  unless (requestInputBytes probe == toInteger extent) (fail "sealed fixture arena lost its exact extent")
  let acquisition = ContinueCodecOriginals (TList [TList [text endpoint,TInt extent]]) (TList images)
  BS.writeFile path (toStrictByteString (encodeTerm
    (scopeCodecTerm (replaceScopeCodecAcquisition acquisition fixture))))
  _ <- readExactScope path >>= either fail pure
  pure path

-- Descriptor-completeness control: mutate only an already admitted packet.
-- This refuses before the strict reader; reached-reader sensitivity is covered
-- separately by incomplete captured canonical promotion below.
-- Its genuine artifact files remain
-- readable, and the remaining image digest is valid, so missing-part refusal
-- cannot be explained by an unreadable trap or a stale image checksum.
missingOwnedPartsRefuse :: FilePath -> IO ()
missingOwnedPartsRefuse path = do
  (_,fixture) <- readScopeCodecFixture path
  (arenas,terms) <- case scopeCodecAcquisition fixture of
    Just (ContinueCodecOriginals arenas (TList images)) -> pure (arenas,images)
    _ -> fail "missing-part control needs an admitted continued packet"
  images <- case deserialiseFromBytes Transport.decodeInputAcquisition
      (BL.fromStrict (toStrictByteString (encodeTerm (scopeCodecField ScopeCodecAcquisition fixture)))) of
    Right (remaining,Transport.ContinueOwnedOriginals images) | BL.null remaining -> pure images
    _ -> fail "admitted continued packet lost its input images"
  unless (length images == length terms) (fail "continued image oracle lost a packet row")
  forM_ [InputInterface,InputPackages,InputCertificate,InputCore,InputNative,InputCensus,InputGraph] $ \kind -> do
    (key,reference) <- case [(key,reference) | Transport.OriginalInputImage _ key _ parts <- images
        , (actual,reference) <- parts, actual == kind] of
      selected : _ -> pure selected
      [] -> fail ("genuine executable packet lacks control kind " ++ show kind)
    trap <- BS.readFile (originalInputPath reference)
    unless (digest trap == originalInputSha256 reference && BS.length trap == originalInputLength reference)
      (fail "missing-part trap differs from its valid original")
    changed <- forM (zip images terms) $ \(Transport.OriginalInputImage producer owner _ parts,term) ->
      if owner /= key then pure term else case term of
        TList [p,u,n,_,TList encodedParts] -> do
          let retained = filter ((/=kind) . fst) parts
              keep part = case part of
                TList (TString tag : _) -> tag /= T.pack (inputKindTag kind)
                _ -> False
          pure (TList [p,u,n,TString (T.pack (inputImageDigest producer owner retained)),
            TList (filter keep encodedParts)])
        _ -> fail "admitted image has another shape"
    let mutated = path ++ ".missing-" ++ inputKindTag kind
    BS.writeFile mutated (toStrictByteString (encodeTerm (scopeCodecTerm
      (replaceScopeCodecAcquisition (ContinueCodecOriginals arenas (TList changed)) fixture))))
    refused <- readExactScope mutated
    unless (either (const True) (const False) refused)
      (fail ("continued packet acquired a missing part from its readable trap: " ++ show kind))
    unchanged <- BS.readFile (originalInputPath reference)
    unless (unchanged == trap) (fail "missing-part refusal changed its original trap")

-- Hold one real proof across collection after its request is gone. Observe
-- the allocation actually in the map, independent of ArtifactBytes equality.
{-# NOINLINE bindWithoutSibling #-}
bindWithoutSibling :: FilePath -> RequestOriginalInputs -> CanonicalInterfaceProof
  -> IO (CanonicalInterfaceProof,Weak.Weak ArtifactBytes)
bindWithoutSibling key custody proof = do
  bytes <- BS.readFile (canonicalCertificatePath proof)
  let sibling = captureArtifactBytes (BS.cons 0 bytes)
  incoming <- either fail pure (transferRequestInputBodies [(key,sibling)] custody)
  observed <- evaluate (requestInputBodies incoming Map.! key)
  weak <- Weak.mkWeakPtr observed Nothing
  bound <- evaluate (bindCanonicalProofInputs incoming proof)
  pure (bound,weak)

missingCapturedProofPartsRefuse :: ExactScope -> IO ()
missingCapturedProofPartsRefuse scope = do
  (key,proof,core) <- case [(key,proof,core) | (key,proof) <- Map.toAscList (scopeModuleInterfaceProofs scope)
      , Just core <- [canonicalCoreArtifact proof]] of
    selected : _ -> pure selected
    [] -> fail "genuine executable scope lacks canonical Core for promotion controls"
  (iface,packages,_) <- case [row | row@(iface,_,_) <- scopeInterfaces scope
      , (exactUnit iface,exactModule iface) == key] of
    [row] -> pure row
    _ -> fail "canonical promotion control lacks one exact interface row"
  let required = [exactPath iface,packages,canonicalCertificatePath proof,canonicalCorePath core]
      native = [originalProductPath product | product <- scopeProducts scope
        , (originalUnit product,originalModule product) == key]
      acquire paths = snd <$> captureRequestInputs Nothing (\reader ->
        mapM_ (\path -> reader path (64 * 1024 * 1024)) paths)
  full <- acquire (required ++ native)
  (bound,other) <- bindWithoutSibling (exactPath iface ++ ".sibling") full proof
  performMajorGC >> performMajorGC
  extra <- Weak.deRefWeak other
  when (isJust extra) (fail "a retained proof owns an unrelated request body")
  _ <- captureCanonicalProofs Nothing [(bound,ExecutableInterfaceUse)]
  forM_ required $ \missing -> do
    trap <- BS.readFile missing
    partial <- acquire (filter (/=missing) (required ++ native))
    rejected <- try (captureCanonicalProofs Nothing
      [(bindCanonicalProofInputs partial proof,ExecutableInterfaceUse)])
      :: IO (Either IOException [CanonicalInterfaceProof])
    unless (either (const True) (const False) rejected)
      (fail ("captured canonical promotion read a missing part from disk: " ++ missing))
    unchanged <- BS.readFile missing
    unless (unchanged == trap) (fail "refused canonical promotion changed its readable trap")

-- This reached-reader control needs an actual admitted canonical proof, not a
-- reconstructed native scope or a replacement owned acquisition envelope.
capturedCanonicalPromotionRefusesReadableMissingInputs :: IO ()
capturedCanonicalPromotionRefusesReadableMissingInputs = withScratch $ \work -> do
  forM_ ["CanonicalSource.hs","CanonicalDependency.hs"] $ \name ->
    copyFile ("test-source-boot/fixtures" </> name) (work </> name)
  original <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty CertifyHomeProductsCompile
    Nothing (work </> "CanonicalSource.hs") [work] Nothing
  fixture <- capturePreparedFixture work original
  path <- writeGenuineExecutionScope ["CanonicalSource","CanonicalDependency"] ["CanonicalSource"] work fixture
  scope <- readExactScope path >>= either fail pure
  missingCapturedProofPartsRefuse scope

-- Raw transfer controls consume actual acquired rows and all three Materializer
-- roots from one genuine issuer completion. Only physical arena endpoints are
-- adapted into this test's existing sealed-byte owner; semantic facts are kept.
-- The Rust fixture compiles and certifies actual values before publishing its
-- packets. Full cold reads independently check each incremental publication.
data WorldValueFixture = NominalWorldValue | CapturedWorldValue

worldValueTypeHistories :: IO ()
worldValueTypeHistories = worldValueTypeHistoriesFor NominalWorldValue

worldCapturedValueTypeHistories :: IO ()
worldCapturedValueTypeHistories = worldValueTypeHistoriesFor CapturedWorldValue

worldHistoricalValueTypeSelections :: IO ()
worldHistoricalValueTypeSelections = withTiming $ withScratch $ \work ->
  bracket (newIORef []) (\owners -> readIORef owners >>= mapM_ hClose) $ \handles -> do
    packet <- newPacketDirectory work "world-historical-type-fixture"
    BS.writeFile (packet </> "request.cbor") (encode (TList [TString "TPSOURCEBOOTHISTORICALVALUETYPE1"]))
    completion <- runPacketProducer WorldValueTypeProducer packet
    bytes <- completedPacketOutput completion (packet </> "world-value-types.cbor")
    (cold,firstOperand,secondOperand) <- worldFixtureTerm bytes >>= \term -> case term of
      TList [TString "TPCWHISTORICALTYPEFIXTURE1",cold,firstOperand,secondOperand] ->
        pure (cold,firstOperand,secondOperand)
      _ -> fail "historical TYPE fixture omitted its genuine versions"
    let writeDescriptor label term = do
          sealed <- sealWorldValueDescriptor handles term
          let path = work </> (label ++ ".cbor")
              body = encode sealed
          BS.writeFile path body
          pure (path,SHA.hash body)
    (path,_) <- writeDescriptor "historical-cold" cold
    owner <- newExactInputOwner
    facts <- readWorldInputsWithOwner owner path
    (aliases,counts,dependencyOwners) <- worldValueColdCensus cold
    bindings <- forM (Map.keys counts) (worldFixtureTerm >=> worldValueBindingOrder)
    unless (worldInputsPrimaryIsEmpty facts && Map.keys aliases == ["first","second"]
        && Map.size counts == 2 && all (== 1) (Map.elems counts)
        && dependencyOwners == Set.singleton ("main","Module")
        && Set.size (Set.fromList (map fst bindings)) == 2)
      (fail "historical TYPE fixture lacks distinct artifacts for one passive module owner")
    withRootedCompilerEnvironment work $
      withResidentCompilerScopes [] $ \runScope -> runScope (pure ()) $ \compiler -> scopedRunGhc compiler $ do
        environment <- getSession
        liftIO (commitWorldInputRetention owner emptyWorldPayloads 0 (pure ()))
        reader <- liftIO (newWorldInputReader owner)
        let demand alias = liftIO $ captureDiagnostics $
              readWorldBindingInputs reader environment facts [alias] >>= either fail (pure . (\(_,_,types) -> types))
            moduleSeal types = exactSha256 . worldTypeEntryArtifact <$>
              maybe (fail "historical demand lost its defining Module") pure (Map.lookup ("main","Module") types)
        (first,firstRead) <- demand "first"
        (second,secondRead) <- demand "second"
        liftIO $ unless (all ((== [1]) . counterValues "exact_iface_read_calls.Module") [firstRead,secondRead])
          (fail "historical TYPE demand must decode each distinct Module seal once")
        firstSeal <- liftIO (moduleSeal first)
        secondSeal <- liftIO (moduleSeal second)
        liftIO $ unless (firstSeal /= secondSeal)
          (fail "individual historical demands collapsed different authenticated TYPE bodies")
        conflict <- liftIO (readWorldBindingInputs reader environment facts ["first","second"])
        liftIO $ case conflict of
          Left "world TYPE contributions select conflicting exact bindings" -> pure ()
          Left reason -> fail ("historical active conflict had another refusal: " ++ reason)
          Right _ -> fail "historical TYPE versions entered one selected owner namespace"
        (retried,retry) <- demand "first"
        liftIO $ unless (counterValues "exact_iface_decode_reuse.Module" retry == [1]
            && null (counterValues "exact_iface_read_calls.Module" retry))
          (fail "conflicting demand discarded the first admitted Module decode")
        retriedSeal <- liftIO (moduleSeal retried)
        liftIO $ unless (retriedSeal == firstSeal && Map.keysSet (worldInputsBindings facts) == Map.keysSet aliases)
          (fail "historical conflict changed the retained predecessor or its individual selection")
        operands <- forM [("first",firstOperand),("second",secondOperand)] $ \(label,operand) -> do
          (operandPath,seal) <- liftIO (writeDescriptor ("historical-operand-" ++ label) operand)
          (value,operandLog) <- liftIO $ captureDiagnostics
            (readWorldCellOperandWithOwner reader environment facts operandPath seal (operandIdentity operand))
          liftIO $ unless (counterValues "exact_iface_decode_reuse.Module" operandLog == [1]
              && null (counterValues "exact_iface_read_calls.Module" operandLog))
            (fail "operand did not borrow the matching historical Module decode")
          pure value
        liftIO $ case mergeWorldTypeInputs (map worldCellOperandBinding operands) (map worldCellOperandTypes operands) of
          Left "world TYPE contributions select conflicting exact bindings" -> pure ()
          Left reason -> fail ("historical operand conflict had another refusal: " ++ reason)
          Right _ -> fail "historical operand versions collapsed before their active join"

worldValueTypeHistoriesFor :: WorldValueFixture -> IO ()
worldValueTypeHistoriesFor fixture = withTiming $ withScratch $ \work ->
  bracket (newIORef []) (\owners -> readIORef owners >>= mapM_ hClose) $ \handles -> do
    packet <- newPacketDirectory work "world-value-type-fixture"
    let request = case fixture of
          NominalWorldValue -> "TPSOURCEBOOTVALUETYPE1"
          CapturedWorldValue -> "TPSOURCEBOOTCAPTUREDVALUETYPE1"
    BS.writeFile (packet </> "request.cbor") (encode (TList [TString request]))
    completion <- runPacketProducer WorldValueTypeProducer packet
    bytes <- completedPacketOutput completion (packet </> "world-value-types.cbor")
    (initial,steps,operand) <- worldFixtureTerm bytes >>= \term -> case term of
      TList [TString "TPCWVALUETYPEFIXTURE1",initial,TList steps,operand] -> pure (initial,steps,operand)
      _ -> fail "World value fixture omitted its matched transport history"
    let writeDescriptor label term = do
          sealed <- sealWorldValueDescriptor handles term
          let path = work </> (label ++ ".cbor")
              body = encode sealed
          BS.writeFile path body
          pure (path,SHA.hash body)
        readCold label term = do
          (path,_) <- writeDescriptor label term
          owner <- newExactInputOwner
          readWorldInputsWithOwner owner path
        readNext label before term = do
          (path,_) <- writeDescriptor label term
          owner <- newExactInputOwner
          readWorldSuccessorWithOwner owner before path
        refuse label action = do
          outcome <- try action
          case outcome of
            Left (WorldInputsFailure WorldInputsCorrupt _) -> pure ()
            Left failure -> throwIO failure
            Right _ -> fail ("World value receiver accepted " ++ label)
        summary facts = (worldInputsIdentityBytes facts,worldInputsCompilerIdentity facts
          ,Map.map (worldBindingRowFactCID . worldBindingRow) (worldInputsBindings facts))
        logicalCharge facts (physicalBytes,physicalEntries) = do
          let (bytes,entries) = worldInputsRetainedCharge facts
          unless (bytes >= physicalBytes && entries >= physicalEntries)
            (fail "World retention charge does not cover its independent live physical census")
          pure (bytes-physicalBytes,entries-physicalEntries)
    original <- readCold "value-initial" initial
    (aliases,counts,_) <- worldValueColdCensus initial
    unless (Map.size aliases == 2 && Set.size (Set.fromList (Map.elems aliases)) == 1
        && not (Map.null counts) && all (== 1) (Map.elems counts))
      (fail "value lifecycle fixture lacks same-CID aliases and nonempty TYPE dependencies")
    let missingDependency (TList fields) = case splitAt 6 fields of
          (prefix,TList [base,visible,TList (_:rest)]:suffix) ->
            TList (prefix ++ [TList [base,visible,TList rest]] ++ suffix)
          _ -> error "value closure refusal needs a genuine dependency row"
        missingDependency _ = error "value closure refusal needs its cold carrier"
    refuse "a missing cold manifest dependency" (readCold "value-missing-dependency" (missingDependency initial))
    crossed <- crossWorldValueManifest initial
    crossedResult <- try (readCold "value-crossed-manifest" crossed)
    case crossedResult of
      Left (WorldInputsFailure WorldInputsCorrupt reason)
        | "compiler world dependency semantic association differs" `isInfixOf` reason -> pure ()
      Left failure -> throwIO failure
      Right _ -> fail "World value receiver accepted a manifest with another semantic association"
    physical <- worldValueColdPhysical initial >>= newIORef
    (final,history) <- foldM (\(before,observed) step -> case step of
      TList [TString label,successor,cold] -> do
        let name = T.unpack label
        (_,beforeCounts,_) <- worldValueColdCensus (if null observed then initial else head observed)
        (_,afterCounts,_) <- worldValueColdCensus cold
        let required = Map.union
              (Map.map (const True) (Map.difference afterCounts beforeCounts))
              (Map.map (const False) (Map.difference beforeCounts afterCounts))
        edits <- case successor of
          TList [TString "TPCWSUCC6",_,_,_,_,TList edits,_] -> forM edits $ \edit -> case edit of
            TList [binding,row] -> pure (encode binding,row /= TNull)
            _ -> fail "value history has an invalid dependency edit"
          _ -> fail "value history omitted its v6 successor"
        unless (Map.fromList edits == required && length edits == Map.size required)
          (fail ("writer dependency transitions differ from independent live-CID census: " ++ name))
        next <- worldSuccessorFacts <$> readNext ("value-next-" ++ name) before successor
        independent <- readCold ("value-cold-" ++ name) cold
        priorPhysical <- readIORef physical
        nextPhysical <- worldValueSuccessorPhysical priorPhysical successor
        coldPhysical <- worldValueColdPhysical cold
        nextPhysicalCharge <- worldValuePhysicalCharge nextPhysical
        coldPhysicalCharge <- worldValuePhysicalCharge coldPhysical
        nextLogicalCharge <- logicalCharge next nextPhysicalCharge
        coldLogicalCharge <- logicalCharge independent coldPhysicalCharge
        unless (nextLogicalCharge == coldLogicalCharge)
          (fail ("incremental logical retention differs from cold after independent physical census: " ++ name
            ++ "; charges=" ++ show (worldInputsRetainedCharge next,worldInputsRetainedCharge independent)
            ++ "; physical=" ++ show (nextPhysicalCharge,coldPhysicalCharge)))
        unless (summary next == summary independent)
          (fail ("incremental receiver differs from full cold admission: " ++ name
            ++ "; world=" ++ show (worldInputsIdentityBytes next == worldInputsIdentityBytes independent)
            ++ "; compiler=" ++ show (worldInputsCompilerIdentity next == worldInputsCompilerIdentity independent)
            ++ "; aliases=" ++ show (Map.map (worldBindingRowFactCID . worldBindingRow) (worldInputsBindings next)
              == Map.map (worldBindingRowFactCID . worldBindingRow) (worldInputsBindings independent))
            ++ "; charges=" ++ show (worldInputsRetainedCharge next,worldInputsRetainedCharge independent)
            ++ "; physical=" ++ show (nextPhysicalCharge,coldPhysicalCharge)))
        unless (Map.null required) $ do
          let omitted = case successor of
                TList [tag,receipt,blocks,primary,visible,TList (_:rest),acquisition] ->
                  TList [tag,receipt,blocks,primary,visible,TList rest,acquisition]
                _ -> error "required transition control lost its genuine edit"
          refuse ("a missing dependency transition at " ++ name)
            (readNext ("value-missing-edit-" ++ name) before omitted)
          retry <- worldSuccessorFacts <$> readNext ("value-retry-" ++ name) before successor
          unless (summary retry == summary next
              && worldInputsRetainedCharge retry == worldInputsRetainedCharge next)
            (fail "refused value transition changed its held predecessor")
        writeIORef physical nextPhysical
        pure (next,cold:observed)
      _ -> fail "World value fixture history has an invalid step") (original,[]) steps
    unless (length history == 7 && Map.null (worldInputsBindings final))
      (fail "World value lifecycle did not reach its last-reference removal")
    withRootedCompilerEnvironment work $
      withResidentCompilerScopes [] $ \runScope -> runScope (pure ()) $ \compiler -> scopedRunGhc compiler $ do
        environment <- getSession
        owner <- liftIO (newExactInputOwner >>= newWorldInputReader)
        -- TYPE custody is demanded by a value manifest, never by a new primary
        -- module association or a newly visible value occurrence.
        (_,_,dependencyOwners) <- liftIO (worldValueColdCensus initial)
        selected <- liftIO (readWorldBindingInputs owner environment original (Map.keys aliases))
          >>= either (liftIO . fail) pure
        let (_,captured,types) = selected
            leafOwnersOf facts = Set.fromList
              [(exactUnit artifact,exactModule artifact)
              | binding <- Map.elems (worldInputsBindings facts)
              , let (artifact,_,_) = worldBindingRowInterface (worldBindingRow binding)]
        liftIO $ unless (not (null captured) && Map.keysSet types == Set.union (leafOwnersOf original) dependencyOwners)
          (fail "manifest demand lost its exact retained TYPE closure")
        sharedCold <- liftIO $ case [cold | TList [TString "distinct-shared",_,cold] <- steps] of
          [cold] -> pure cold
          _ -> fail "value history omitted its two distinct simultaneously selected leaves"
        shared <- liftIO (readCold "value-simultaneous-leaves" sharedCold)
        (sharedAliases,_,sharedOwners) <- liftIO (worldValueColdCensus sharedCold)
        (_,_,sharedTypes) <- liftIO (readWorldBindingInputs owner environment shared (Map.keys sharedAliases))
          >>= either (liftIO . fail) pure
        liftIO $ unless (Set.size (leafOwnersOf shared) == 2
            && Map.keysSet sharedTypes == Set.union (leafOwnersOf shared) sharedOwners)
          (fail "simultaneous leaf demand dropped a selected leaf from its complete TYPE closure")
        -- This changes receiver DATA coherently, not Rust issuance evidence.
        -- Passive selection alternatives can coexist, but one demand cannot
        -- collapse different exact bindings merely because artifacts agree.
        alternateCold <- liftIO (forkWorldValueDependencySelection sharedCold)
        alternate <- liftIO (readCold "value-passive-selection-alternative" alternateCold)
        liftIO $ unless (Map.keysSet (worldInputsBindings alternate) == Map.keysSet (worldInputsBindings shared))
          (fail "passive TYPE alternative changed the visible namespace")
        forM_ ["left","second"] $ \alias -> do
          result <- liftIO (readWorldBindingInputs owner environment alternate [alias])
          liftIO $ case result of
            Right _ -> pure ()
            Left reason -> fail ("passive exact selection refused its individual demand: " ++ reason)
        combined <- liftIO (readWorldBindingInputs owner environment alternate ["left","second"])
        liftIO $ case combined of
          Left "world TYPE contributions select conflicting exact bindings" -> pure ()
          Left reason -> fail ("active exact-selection conflict had another refusal: " ++ reason)
          Right _ -> fail "active TYPE demand collapsed same-artifact different-selection bindings"
        primary <- liftIO (readWorldTypeInputs owner environment original (Set.toList dependencyOwners))
        liftIO $ case primary of
          Left _ -> pure ()
          Right _ -> fail "dependency-only TYPE custody became primary selection"
        liftIO $ unless (Map.keysSet (worldInputsBindings original) == Map.keysSet aliases)
          (fail "dependency-only value rows entered the visible namespace")
        (operandPath,seal) <- liftIO (writeDescriptor "value-operand" operand)
        admitted <- liftIO (readWorldCellOperandWithOwner owner environment final operandPath seal (operandIdentity operand))
        (operandLeaf,operandDependencies) <- liftIO $ case operand of
          TList [TString "TPCWCELLOPERAND2",_,_,_,leaf,TList dependencies,_] -> do
            root <- worldValueTransportOwner leaf
            owners <- forM dependencies $ \entry -> case entry of
              TList [_,row] -> worldValueTransportOwner row
              _ -> fail "operand census needs binding-keyed dependency rows"
            pure (root,Set.fromList owners)
          _ -> fail "operand census needs its complete v2 carrier"
        liftIO $ unless (not (Set.null operandDependencies)
            && Map.keysSet (worldCellOperandTypes admitted) == Set.insert operandLeaf operandDependencies)
          (fail "operand lost its independently owned TYPE dependencies after World retirement")
        liftIO $ unless (worldInputsPrimaryIsEmpty original && not (Set.null operandDependencies))
          (fail "operand-local TYPE control needs an empty World primary and nonempty operand dependencies")
        aliasedOperand <- liftIO (aliasWorldValueOperand work operand)
        (aliasedPath,aliasedSeal) <- liftIO (writeDescriptor "value-operand-physical-alias" aliasedOperand)
        aliased <- liftIO (readWorldCellOperandWithOwner owner environment original aliasedPath aliasedSeal (operandIdentity operand))
        liftIO $ unless (worldBindingRowFactCID (worldBindingRow (worldCellOperandBinding aliased))
            == worldBindingRowFactCID (worldBindingRow (worldCellOperandBinding admitted)))
          (fail "operand physical aliases changed its genuine logical row CID")
        liftIO $ do
          unless (aliasedSeal /= seal && operandIdentity aliasedOperand == operandIdentity operand)
            (fail "repacking control did not change physical seal while retaining semantic identity")
          refuse "a wrong physical operand seal" $
            readWorldCellOperandWithOwner owner environment original aliasedPath seal (operandIdentity operand)
          refuse "a wrong semantic operand seal" $
            readWorldCellOperandWithOwner owner environment original aliasedPath aliasedSeal (BS.replicate 32 0)
          let changedReferences = case operand of
                TList [tag,exposure,TList [TList symbol,variable,scope,generation,TBytes cid],blocks,leaf,deps,acquisition] ->
                  let replace index value values = take index values ++ [value] ++ drop (index+1) values
                      reference = [TList symbol,variable,scope,generation,TBytes cid]
                      build selectedExposure selectedReference = TList [tag,selectedExposure,TList selectedReference,blocks,leaf,deps,acquisition]
                  in build (if exposure == TInt 0 then TInt 1 else TInt 0) reference
                    : [build exposure (replace 0 (TList (replace index value symbol)) reference)
                       | (index,value) <- [(0,TString "foreign"),(1,TString "Foreign"),(2,TString "type"),(3,TString "foreign"),(4,TString "Record")]]
                    ++ [build exposure (replace index (TInt 999999) reference) | index <- [1,2,3]]
                    ++ [build exposure (replace 4 (TBytes (BS.pack [1,113,18,32] <> BS.replicate 32 0)) reference)]
                _ -> error "operand coordinate controls require the full reference"
          forM_ (zip [0 :: Int ..] changedReferences) $ \(index,changed) ->
            refuse "a changed operand reference under the planned semantic identity" $ do
              (path,sha) <- writeDescriptor ("operand-coordinate-" ++ show index) changed
              readWorldCellOperandWithOwner owner environment original path sha (operandIdentity operand)
        liftIO $ case mergeWorldTypeInputs
            (worldCellOperandBinding aliased:Map.elems (worldInputsBindings original))
            [types,worldCellOperandTypes aliased] of
          Right joined | Map.keysSet joined == Map.keysSet types -> pure ()
          Left reason -> fail ("World/operand physical aliases failed logical agreement: " ++ reason)
          _ -> fail "World/operand physical alias merge widened its selected TYPE owners"
        let withoutDependencies = case operand of
              TList [tag,exposure,reference,blocks,leaf,_,acquisition] ->
                TList [tag,exposure,reference,blocks,leaf,TList [],acquisition]
              _ -> error "operand closure control needs its v2 carrier"
        liftIO $ refuse "an operand without its required TYPE closure" $ do
          (path,sha) <- writeDescriptor "value-operand-missing-dependencies" withoutDependencies
          readWorldCellOperandWithOwner owner environment final path sha (operandIdentity operand)

operandIdentity :: Term -> BS.ByteString
operandIdentity (TList [TString "TPCWCELLOPERAND2",exposure,reference,_,_,_,_]) =
  SHA.hash (encode (TList [TString "TPCWCELLOPERANDIDENTITY1",exposure,reference]))
operandIdentity _ = error "operand identity control requires a v2 descriptor"

operandRequestIdentity :: WorldCellOperandRequest -> BS.ByteString
operandRequestIdentity (WorldCellOperandRequest _ _ semantic) = semantic

-- Recompute references from distinct raw row-fact CIDs, independently of the
-- receiver's retained counts and successor implementation.
worldValueColdCensus :: Term -> IO (Map.Map String BS.ByteString,Map.Map BS.ByteString Int,Set.Set (String,String))
worldValueColdCensus (TList [TString "TPCWORLD",TInt 6,_,_,_,_,TList [_,_,TList dependencies],_,TBytes visibility,_,TList blocks]) = do
  pairs <- forM blocks $ \entry -> case entry of
    TList [TBytes cid,TBytes body] -> pure (cid,body)
    _ -> fail "value census needs genuine CID/body blocks"
  root <- worldFixtureTerm visibility >>= \term -> case term of
    TList [TString "TPCWBIND4",_,TBytes cid] -> pure cid
    _ -> fail "value census needs the exact occurrence root"
  rows <- worldFixtureHamtRows pairs root
  aliases <- forM rows $ \entry -> case entry of
    (TString name,TList [_,_,_,_,reference]) -> (,) (T.unpack name) <$> worldFixtureLink reference
    _ -> fail "value census needs exact occurrence/row-CID facts"
  manifests <- forM (Set.toList (Set.fromList (map snd aliases))) $ \cid ->
    worldFixtureBlock pairs cid >>= \term -> case term of
      TList [_,_,_,_,TList manifest] -> forM manifest $ \entry -> case entry of
        TList [binding,_] -> pure (encode binding)
        _ -> fail "value census needs exact dependency associations"
      _ -> fail "value census needs the current coupled row fact"
  supplied <- forM dependencies $ \entry -> case entry of
    TList [binding,TList [TList [TString unit,TString name,_,_,_,_,_,_],_]] ->
      pure (encode binding,(T.unpack unit,T.unpack name))
    _ -> fail "value census needs binding-keyed dependency transport"
  let counts = Map.fromListWith (+) [(binding,1 :: Int) | binding <- concat manifests]
  unless (Map.keysSet counts == Set.fromList (map fst supplied) && length supplied == Map.size counts)
    (fail "producer cold dependency transport differs from independent live-CID manifests")
  pure (Map.fromList aliases,counts,Set.fromList (map snd supplied))
worldValueColdCensus _ = fail "value census needs a complete v6 cold World"

worldValueTransportOwner :: Term -> IO (String,String)
worldValueTransportOwner (TList [TList [TString unit,TString name,_,_,_,_,_,_],_]) =
  pure (T.unpack unit,T.unpack name)
worldValueTransportOwner _ = fail "value census needs an exact offered interface row"

type WorldValuePhysical = (Map.Map BS.ByteString Term,Map.Map T.Text (Integer,T.Text))

worldValueColdPhysical :: Term -> IO WorldValuePhysical
worldValueColdPhysical (TList [TString "TPCWORLD",_,_,_,_,_,TList [TList base,TList visible,TList dependencies],acquisition,_,_,_]) = do
  ordinary <- concat <$> forM [(0,base),(1,visible)] (\(kind,rows) -> forM rows $ \row -> do
    (unit,name) <- worldValueTransportOwner row
    pure (encode (TList [TInt kind,TList [TString (T.pack unit),TString (T.pack name)]]),row))
  retained <- forM dependencies $ \entry -> case entry of
    TList [binding,row] -> pure (encode (TList [TInt 2,binding]),row)
    _ -> fail "physical census needs exact dependency rows"
  parts <- worldValuePartInventory acquisition
  pure (Map.fromList (ordinary ++ retained),parts)
worldValueColdPhysical _ = fail "physical census needs a complete cold World"

worldValueSuccessorPhysical :: WorldValuePhysical -> Term -> IO WorldValuePhysical
worldValueSuccessorPhysical (rows,parts) (TList [TString "TPCWSUCC6",_,_,TList primary,TList visible,TList dependencies,acquisition]) = do
  incoming <- worldValuePartInventory acquisition
  forM_ (Map.toList (Map.intersectionWith (,) incoming parts)) $ \(_,facts) ->
    unless (uncurry (==) facts) (fail "physical census observed conflicting bytes at one retained path")
  edits <- concat <$> forM [(0,primary),(1,visible),(2,dependencies)] (\(kind,changes) -> forM changes $ \entry -> case entry of
    TList [key,row] | kind == 2 -> pure (encode (TList [TInt kind,key]),row)
    TList [unit,name,row] | kind /= 2 -> pure (encode (TList [TInt kind,TList [unit,name]]),row)
    _ -> fail "physical census needs exact successor row edits")
  let changed = foldl (\held (key,row) -> if row == TNull then Map.delete key held else Map.insert key row held) rows edits
  pure (changed,Map.union incoming parts)
worldValueSuccessorPhysical _ _ = fail "physical census needs its current successor"

worldValuePartInventory :: Term -> IO (Map.Map T.Text (Integer,T.Text))
worldValuePartInventory (TList [TString "TPCWORLDFIXTUREBYTES2",_,TList images]) = do
  parts <- concat <$> forM images (\image -> case image of
    TList [_,_,_,_,TList parts] -> forM parts $ \part -> case part of
      TList [_,TString path,TString seal,count,_,_] -> do
        size <- case count of
          TInt size | size >= 0 -> pure (toInteger size)
          TInteger size | size >= 0 -> pure size
          _ -> fail "physical census needs unsigned part lengths"
        pure (path,(size,seal))
      _ -> fail "physical census needs exact owned input parts"
    _ -> fail "physical census needs exact owned images")
  foldM (\held (path,facts) -> case Map.lookup path held of
    Just previous | previous /= facts -> fail "physical census observed incompatible aliases"
    _ -> pure (Map.insert path facts held)) Map.empty parts
worldValuePartInventory _ = fail "physical census needs explicit fixture DATA"

worldValuePhysicalCharge :: WorldValuePhysical -> IO (Integer,Int)
worldValuePhysicalCharge (rows,parts) = do
  metadata <- forM (Map.elems rows) $ \row -> case row of
    TList [TList [_,_,path,seal,_,packages,packageSeal,TList (_:proof)],_] ->
      pure ([path,seal,packages,packageSeal] ++ filter (/= TNull) proof)
    _ -> fail "physical census needs the current offered row"
  let paths = Set.fromList [path | fields <- metadata,(index,TString path) <- zip [0 :: Int ..] fields,even index]
      selected = Map.restrictKeys parts paths
  unless (Map.keysSet selected == paths) (fail "physical census lost a live row's owned part")
  textBytes <- forM (concat metadata) $ \field -> case field of
    TString value -> pure (toInteger (BS.length (TE.encodeUtf8 value)))
    _ -> fail "physical census needs path and seal text"
  pure (sum (map (fst . snd) (Map.toList selected)) + sum textBytes,Map.size selected)

-- Preserve the genuine physical rows and rehash only a deliberately corrupted
-- row-fact association plus its parents, so CID integrity cannot mask refusal.
crossWorldValueManifest :: Term -> IO Term
crossWorldValueManifest original@(TList [_,_,_,_,_,_,_,_,_,_,TList blocks]) = do
  pairs <- forM blocks $ \entry -> case entry of
    TList [TBytes cid,TBytes body] -> pure (cid,body)
    _ -> fail "manifest corruption needs genuine CID/body blocks"
  (aliases,_,_) <- worldValueColdCensus original
  cid <- maybe (fail "manifest corruption needs a live row fact") pure (Map.lookupMin aliases >>= Just . snd)
  row <- worldFixtureBlock pairs cid
  replacement <- case row of
    TList [semantic,leaf,certified,receipt,TList (TList [binding,TList [unit,name,TBytes seal,image,role,requires]]:rest)] ->
      pure (TList [semantic,leaf,certified,receipt,TList
        (TList [binding,TList [unit,name,TBytes (BS.map (`xor` 1) seal),image,role,requires]]:rest)])
    _ -> fail "manifest corruption needs a nonempty genuine dependency manifest"
  rewriteWorldValueRowFact original cid replacement
crossWorldValueManifest _ = fail "manifest corruption needs its complete cold carrier"

rewriteWorldValueRowFact :: Term -> BS.ByteString -> Term -> IO Term
rewriteWorldValueRowFact (TList [tag,version,TBytes restoration,source,producer,profile,rows,acquisition,TBytes visibility,TBytes primary,TList blocks]) cid replacement = do
  pairs <- forM blocks $ \entry -> case entry of
    TList [TBytes key,TBytes body] -> pure (key,body)
    _ -> fail "row-fact mutation needs genuine CID/body blocks"
  (scope,bindingRoot) <- worldFixtureTerm visibility >>= \term -> case term of
    TList [TString "TPCWBIND4",scope,TBytes root] -> pure (scope,root)
    _ -> fail "manifest corruption needs its actual occurrence root"
  receipt <- worldFixtureTerm restoration
  lexical <- case receipt of
    TList [_,_,_,_,_,_,_,_,_,TBytes root] -> pure root
    _ -> fail "manifest corruption needs its semantic restoration"
  (roots,changed) <- rewriteWorldFixtureBlock cid replacement [primary,bindingRoot,lexical] pairs
  case (roots,receipt) of
    ([selected,bindings,surface],TList fields) | selected == primary && surface == lexical -> do
      let changedReceipt = TList (take 8 fields ++ [TBytes bindings] ++ drop 9 fields)
          changedVisibility = TList [TString "TPCWBIND4",scope,TBytes bindings]
      pure (TList [tag,version,TBytes (encode changedReceipt),source,producer,profile,rows,acquisition
        ,TBytes (encode changedVisibility),TBytes primary
        ,TList [TList [TBytes key,TBytes body] | (key,body) <- changed]])
    _ -> fail "manifest corruption changed another compiler root"
rewriteWorldValueRowFact _ _ _ = fail "row-fact mutation needs its complete cold carrier"

-- A decoder-boundary alternative keeps the genuine artifact and physical
-- interface while changing only its selected binding association. It makes no
-- claim that Rust would issue a proof for these deliberately changed facts.
forkWorldValueDependencySelection :: Term -> IO Term
forkWorldValueDependencySelection original@(TList fields) = do
  (aliases,counts,_) <- worldValueColdCensus original
  cid <- maybe (fail "selection control needs the second genuine value") pure (Map.lookup "second" aliases)
  pairs <- case reverse fields of
    TList blocks:_ -> forM blocks $ \entry -> case entry of
      TList [TBytes key,TBytes body] -> pure (key,body)
      _ -> fail "selection control needs CID/body blocks"
    _ -> fail "selection control omitted its frontier"
  row <- worldFixtureBlock pairs cid
  (replacement,previous,revised) <- case row of
    TList [semantic,leaf,certified,receipt,TList manifest] -> do
      previous <- case [binding | TList [binding,_] <- manifest
          ,Map.findWithDefault 0 (encode binding) counts > 1] of
        previous:_ -> pure previous
        _ -> fail "selection control needs a genuinely shared dependency"
      revised <- case previous of
        TMap entries -> TMap <$> forM entries (\entry -> case entry of
          (TString "selection",TList (TInt byte:rest)) ->
            pure (TString "selection",TList (TInt (byte `xor` 1):rest))
          other -> pure other)
        _ -> fail "selection control needs an exact artifact binding"
      before <- worldValueBindingOrder previous
      after <- worldValueBindingOrder revised
      unless (fst before == fst after && snd before /= snd after)
        (fail "selection control did not preserve the artifact and change the selection")
      changed <- forM manifest $ \entry -> case entry of
        TList [binding,value] -> do
          let actual = if binding == previous then revised else binding
          key <- worldValueBindingOrder actual
          pure (key,TList [actual,value])
        _ -> fail "selection control needs complete manifest associations"
      pure (TList [semantic,leaf,certified,receipt,TList (map snd (sortOn fst changed))],previous,revised)
    _ -> fail "selection control needs the complete coupled row fact"
  changed <- rewriteWorldValueRowFact original cid replacement
  case changed of
    TList carrier -> case splitAt 6 carrier of
      (prefix,TList [base,visible,TList dependencies]:rest) -> do
        supplied <- case [value | TList [binding,value] <- dependencies,binding == previous] of
          [value] -> pure value
          _ -> fail "selection control lacks its genuine physical dependency"
        ordered <- forM (TList [revised,supplied]:dependencies) $ \entry -> case entry of
          TList [binding,_] -> (,) <$> worldValueBindingOrder binding <*> pure entry
          _ -> fail "selection control needs binding-keyed dependency transport"
        pure (TList (prefix ++ [TList [base,visible,TList (map snd (sortOn fst ordered))]] ++ rest))
      _ -> fail "selection control lost the cold row table"
    _ -> fail "selection control lost its cold carrier"
forkWorldValueDependencySelection _ = fail "selection control needs a cold World"

worldValueBindingOrder :: Term -> IO (BS.ByteString,BS.ByteString)
worldValueBindingOrder binding = (,) <$> digestField "artifact" <*> digestField "selection"
  where
    digestField name = worldFixtureField name binding >>= \field -> case field of
      TList values | length values == 32 -> BS.pack <$> forM values (\value -> case value of
        TInt byte | byte >= 0 && byte <= 255 -> pure (fromIntegral byte)
        _ -> fail "selection control needs fixed digest bytes")
      _ -> fail "selection control needs exact binding digests"

aliasWorldValueOperand :: FilePath -> Term -> IO Term
aliasWorldValueOperand work (TList [tag,exposure,reference,blocks,leaf,dependencies,acquisition@(TList [kind,arenas,images])]) = do
  parts <- worldValuePartInventory acquisition
  let aliases = Map.fromList [(path,T.pack (work </> ("absent-operand-type-alias-" ++ show index)))
        | (index,path) <- zip [0 :: Int ..] (Map.keys parts)]
      relocate (TString value) = TString (Map.findWithDefault value value aliases)
      relocate (TList values) = TList (map relocate values)
      relocate value = value
  forM_ (Map.elems aliases) $ \path -> do
    exists <- doesFileExist (T.unpack path)
    when exists (fail "operand alias control requires absent physical paths")
  pure (TList [tag,exposure,reference,blocks,relocate leaf,relocate dependencies,TList [kind,arenas,relocate images]])
aliasWorldValueOperand _ _ = fail "operand alias control needs its complete owned descriptor"

sealWorldValueDescriptor :: IORef [Handle] -> Term -> IO Term
sealWorldValueDescriptor handles (TList fields) = do
  index <- case fields of
    TString "TPCWORLD":_ -> pure 7
    TString "TPCWSUCC6":_ -> pure 6
    TString "TPCWCELLOPERAND2":_ -> pure 6
    _ -> fail "value fixture has an unsupported descriptor"
  case splitAt index fields of
    (prefix,TList [TString "TPCWORLDFIXTUREBYTES2",TList arenas,images]:rest) -> do
      endpoints <- forM arenas $ \entry -> case entry of
        TList [TString path,extent] -> do
          bytes <- BS.readFile (T.unpack path)
          unless (extent == TInt (BS.length bytes) || extent == TInteger (toInteger (BS.length bytes)))
            (fail "value fixture arena extent differs from its retained bytes")
          mask $ \_ -> do
            (handle,endpoint) <- acquireSealedInputBytes bytes
            modifyIORef' handles (handle:)
            pure (TList [TString (T.pack endpoint),extent])
        _ -> fail "value fixture omitted its durable arena DATA"
      pure (TList (prefix ++ [TList [TString "continue-originals",TList endpoints,images]] ++ rest))
    _ -> fail "value fixture omitted its explicit DATA acquisition"
sealWorldValueDescriptor _ _ = fail "value fixture descriptor is not an array"

semanticWorldInputControls :: Maybe [String] -> Maybe BS.ByteString
  -> IORef [Handle] -> FilePath -> FilePath -> BS.ByteString -> IO ()
semanticWorldInputControls published interfaceOnlyParcel handles work scopePath contextParcel = do
  scope <- readExactScope scopePath >>= either fail pure
  producer <- rawHex (scopeProducerSha256 scope)
  let encode = toStrictByteString . encodeTerm
      decode bytes = case deserialiseFromBytes decodeTerm (BL.fromStrict bytes) of
        Right (remaining,value) | BL.null remaining -> pure value
        _ -> fail "world fixture needs one complete CBOR value"
      decodePairs (TList entries) = forM entries $ \entry -> case entry of
        TList [TBytes cid,TBytes body] -> pure (cid,body)
        _ -> fail "world fixture needs exact CID/body pairs"
      decodePairs _ = fail "world fixture omitted its block array"
      parcel bytes = decode bytes >>= \term -> case term of
        TList [TBytes root,TBytes primary,TList rows,acquisition,pairs,TBytes lexical] -> do
          blocks <- decodePairs pairs
          pure (root,primary,rows,acquisition,blocks,lexical)
        _ -> fail "world fixture needs opaque Context commitment, selected primary, rows, owned bytes and blocks"
      fixture operation arguments = do
        path <- issueCodecFixturePacket work (operation ++ ".cbor") (encode
          (TList [TString "TPCODECFIXTURE1",TString (T.pack operation),TList arguments]))
        BS.readFile path
      sealed (TList [TString "TPCWORLDFIXTUREBYTES2",TList arenas,images]) = do
        live <- forM arenas $ \entry -> case entry of
          TList [TString path,extent] -> do
            amount <- unsigned extent
            bytes <- BS.readFile (T.unpack path)
            unless (toInteger (BS.length bytes) == amount) (fail "world fixture arena extent drifted")
            mask $ \_ -> do
              (handle,endpoint) <- acquireSealedInputBytes bytes
              modifyIORef' handles (handle:)
              pure (TList [TString (T.pack endpoint),extent])
          _ -> fail "world fixture needs exact durable arena DATA"
        pure (TList [TString "continue-originals",TList live,images])
      sealed _ = fail "world fixture bytes were not explicitly DATA before resealing"
      links (TTagged 42 (TBytes bytes)) | not (BS.null bytes),BS.head bytes == 0 = [BS.tail bytes]
      links (TList values) = concatMap links values
      links (TMap values) = concatMap (\(key,value) -> links key ++ links value) values
      links _ = []
      reachable roots pairs = do
        let available = Map.fromList pairs
            visit seen [] = pure seen
            visit seen (cid:rest) | Set.member cid seen = visit seen rest
            visit seen (cid:rest) = case Map.lookup cid available of
              Nothing -> fail "genuine world fixture omitted a reachable block"
              Just body -> decode body >>= \term -> visit (Set.insert cid seen) (links term ++ rest)
        selected <- visit Set.empty roots
        pure (Map.toAscList (Map.restrictKeys available selected))
  (context,primary,base,durable,contextBlocks,lexical) <- parcel contextParcel
  case published of
    Nothing -> unless (length base == 2) (fail "genuine primary control needs both acquired owners")
    Just _ -> unless (not (null base)) (fail "genuine Published control needs acquired primary rows")
  acquisition <- sealed durable
  worldPrimaryCoverage published primary contextBlocks
  (emptyContext,emptyPrimary,emptyBase,emptyDurable,emptyBlocks,emptyLexical) <- fixture "world-context-blocks" [TBytes producer] >>= parcel
  unless (lexical == emptyLexical) (fail "empty lexical fixture changed across genuine context issuances")
  unless (null emptyBase) (fail "empty issuer unexpectedly published primary rows")
  emptyAcquisition <- sealed emptyDurable
  let emptyBinding = emptyPrimary
  blockPairs <- reachable [primary,emptyBinding,lexical] (contextBlocks ++ emptyBlocks)
  stringBytes <- fixture "world-blocks" []
  (hamtRoot,hamtBlocks) <- decode stringBytes >>= \term -> case term of
    TList [TBytes root,pairs] -> (,) root <$> decodePairs pairs
    _ -> fail "String HAMT fixture changed"
  worldHamtControls hamtRoot hamtBlocks
  let sources = "TPCSRC01" <> BS.replicate 8 0
      sourcePath = work </> "world-seal-sources.bin"
      profile = BS.replicate 32 97
      text = TString . T.pack
      blocks pairs = TList [TList [TBytes cid,TBytes body] | (cid,body) <- pairs]
      visibility root = encode (TList [TString "TPCWBIND4",TInt 0,TBytes root])
      restorationWithLexical version root associations occurrences surface = encode (TList
        [TString "TPCWREST",TInt version,TBytes root,TBytes (SHA.hash sources),TBytes producer
        ,TBytes profile,TInt 0,TBytes associations,TBytes occurrences,TBytes surface])
      restoration version root associations occurrences = restorationWithLexical version root associations occurrences lexical
      product = restoration 6 context primary emptyBinding
      compilerIdentity = digest (encode (TList [TString "TPCWINPUT1",TBytes (SHA.hash sources)
        ,TBytes producer,TBytes profile,TInt 0,TBytes primary,TBytes emptyBinding,TBytes lexical]))
      packet version receipt root pairs rows visible inputs occurrences = TList
        [TString "TPCWORLD",TInt version,TBytes receipt,text sourcePath,TBytes producer,TBytes profile
        ,TList [TList rows,TList visible,TList []],inputs,TBytes (visibility occurrences),TBytes root,blocks pairs]
      originalPacket = packet 6 product primary blockPairs base [] acquisition emptyBinding
      readPacket label term = do
        let path = work </> (label ++ ".world.cbor")
        BS.writeFile path (encode term)
        owner <- newExactInputOwner
        readWorldInputsWithOwner owner path
      requireCorrupt expected label term = do
        result <- try (readPacket label term) :: IO (Either WorldInputsFailure WorldInputFacts)
        case result of
          Left (WorldInputsFailure WorldInputsCorrupt reason)
            | maybe True (\cause -> reason == cause || show cause `isInfixOf` reason) expected -> pure ()
          Left failure -> throwIO failure
          Right _ -> fail ("world association reader accepted mutation: " ++ label)
      replaceFirst value (_:rest) = value:rest
      replaceFirst _ [] = error "world association control requires a genuine row"
      retag (TList [TList [u,n,path,sha,requires,packages,packageSha,_],image]) =
        TList [TList [u,n,path,sha,requires,packages,packageSha,TList [TString "join"]],image]
      retag _ = error "world role control requires a genuine eight-field row"
      changeRequires (TList [TList [u,n,path,sha,TList requires,packages,packageSha,evidence],image]) =
        TList [TList [u,n,path,sha,TList (TList [TString "other-unit",TString "Other.Module"]:requires),packages,packageSha,evidence],image]
      changeRequires _ = error "world requirement control requires a genuine row"
  BS.writeFile sourcePath sources
  (original,admissionDiagnostics) <- captureDiagnostics (readPacket "world-v6-valid" originalPacket)
  unless (sum (counterValues "package_proof.sidecar_decodes" admissionDiagnostics) == toInteger (length base))
    (fail "World admission did not parse each selected row's package sidecar exactly once")
  unless (worldInputsIdentityBytes original == SHA.hash product
      && worldInputsCompilerIdentity original == compilerIdentity
      && Map.null (worldInputsBindings original) && worldInputsBindingScope original == 0
      && not (worldInputsPrimaryIsEmpty original))
    (fail "cold v6 reader lost actual primary selection or occurrence identity")
  unless (context /= emptyContext) (fail "opaque correlation control requires two genuine Context commitments")
  correlated <- readPacket "world-v6-opaque-correlation"
    (packet 6 (restoration 6 emptyContext primary emptyBinding) primary blockPairs base [] acquisition emptyBinding)
  unless (worldInputsIdentityBytes correlated /= worldInputsIdentityBytes original
      && worldInputsCompilerIdentity correlated == worldInputsCompilerIdentity original)
    (fail "opaque runtime correlation leaked into compiler-input identity")
  selectedOwners <- forM base $ \entry -> case entry of
    TList [TList [TString unit,TString name,_,_,_,_,_,_],_] -> pure (T.unpack unit,T.unpack name)
    _ -> fail "genuine primary control lost its actual row owner"
  unless (all (worldHasSelectedSource original) selectedOwners)
    (fail "genuine Context source owners lost their exact acquired association")
  let candidates = Map.fromList [(key,()) | key <- selectedOwners]
      covered = worldPrimaryKeysCoveredBy original
  unless (covered candidates && covered (Map.insert ("extra","Unused") () candidates))
    (fail "selected primaries were not covered by their own candidate inventory")
  forM_ selectedOwners $ \key@(_,name) ->
    when (covered (Map.insert ("foreign-unit",name) () (Map.delete key candidates)))
      (fail "another unit's same-named module hid a missing primary")
  -- A dependency table is the exact census of live value manifests. Genuine
  -- primary custody cannot make an unreferenced dependency binding live.
  primaryRows <- worldFixtureHamtRows blockPairs primary
  dependencyBinding <- case primaryRows of
    (owner,reference):_ -> do
      unit <- worldFixtureField "unit" owner
      name <- worldFixtureField "module" owner
      fact <- worldFixtureLink reference >>= worldFixtureBlock blockPairs
      binding <- case fact of
        TList [TString "TPCWPRIMARY3",TList (_:interface:_),_] -> pure interface
        _ -> fail "dependency census control needs a genuine primary interface binding"
      row <- case [row | row@(TList [TList [u,n,_,_,_,_,_,_],_]) <- base
          , (u,n) == (unit,name)] of
        [row] -> pure row
        _ -> fail "dependency census control needs its exact admitted transport row"
      pure (binding,row)
    _ -> fail "dependency census control needs a selected primary row"
  let (dependencyKey,dependencyRow) = dependencyBinding
      withDependencies dependencies (TList fields) = case splitAt 6 fields of
        (prefix,TList [rows,visible,_]:rest) ->
          TList (prefix ++ [TList [rows,visible,TList dependencies]] ++ rest)
        _ -> error "dependency census control lost its current World carrier"
      withDependencies _ _ = error "dependency census control needs a World carrier"
      unreferencedDependency = TList [dependencyKey,dependencyRow]
  requireCorrupt (Just "compiler world dependency row census differs from live row facts")
    "world-unreferenced-dependency" (withDependencies [unreferencedDependency] originalPacket)
  unless (null (worldLexicalImportLines (worldInputsLexicalSurface original))
      && isNothing (worldLexicalDeclaration (worldInputsLexicalSurface original)))
    (fail "empty published lexical selection was inferred from other acquired interfaces")
  let orderedImports = ["import qualified Data.List as L","import qualified Data.Map as Empty ()","import Data.Set hiding (map)"]
      importsBody = encode (TList [TString "TPCWLEX2",TList (map text orderedImports),TNull,TNull])
  importsRoot <- worldFixtureCID importsBody
  importsPairs <- reachable [primary,emptyBinding,importsRoot]
    ((importsRoot,importsBody):blockPairs)
  imported <- readPacket "world-v6-ordered-lexical" (packet 6
    (restorationWithLexical 6 context primary emptyBinding importsRoot)
    primary importsPairs base [] acquisition emptyBinding)
  unless (worldLexicalImportLines (worldInputsLexicalSurface imported) == orderedImports
      && isNothing (worldLexicalDeclaration (worldInputsLexicalSurface imported))
      && worldInputsIdentityBytes imported /= worldInputsIdentityBytes original)
    (fail "world product lost ordered import qualification, explicit empty selection or lexical identity")
  let rawImportsBody = encode (TList [TString "TPCWLEX2",TList [text "qualified Data.List as L"],TNull,TNull])
  rawImportsRoot <- worldFixtureCID rawImportsBody
  rawImportsPairs <- reachable [primary,emptyBinding,rawImportsRoot] ((rawImportsRoot,rawImportsBody):blockPairs)
  requireCorrupt (Just "published compiler imports require complete import lines") "world-raw-import-spec"
    (packet 6 (restorationWithLexical 6 context primary emptyBinding rawImportsRoot)
      primary rawImportsPairs base [] acquisition emptyBinding)
  -- Exercise the decoded syntax through the same GHC checked pipeline used by
  -- observations, rather than only comparing a serialized list of strings.
  let importLines = worldLexicalImportLines (worldInputsLexicalSurface imported)
      probePath = work </> "WorldLexicalProbe.hs"
      writeProbe expression = writeFile probePath (unlines
        (["module WorldLexicalProbe where"] ++ importLines ++ ["value = " ++ expression]))
      checkProbe = void (runPipelineSessionSelected CheckedEnvironment Set.empty GeneralCompile
        Nothing probePath [work] Nothing)
  writeProbe "L.reverse ([1,2] :: [Int])"
  checkProbe
  writeProbe "Empty.empty"
  emptyImport <- try checkProbe :: IO (Either SomeException ())
  case emptyImport of
    Left failure | Just _ <- sourceFailureDiagnostics failure -> pure ()
    Left failure -> throwIO failure
    Right () -> fail "explicit empty import made an unselected package name available"
  let observationFragment = "module WorldObservation where\nobservation = let value = value in value\n"
      observationTerm profile native = TList [profile,text observationFragment,TList (map text orderedImports),native]
      observationPacket value = do
        let body = encode (TList [TString "TPCWLEX2",TList [],TNull,value])
        root <- worldFixtureCID body
        pairs <- reachable [primary,emptyBinding,root] ((root,body):blockPairs)
        pure (packet 6 (restorationWithLexical 6 context primary emptyBinding root)
          primary pairs base [] acquisition emptyBinding)
  forM_ [(0,WorldWorkbenchObservation),(1,WorldHostCarrierObservation)] $ \(profile,expected) -> do
    offered <- observationPacket (observationTerm (TInt profile) TNull)
    observed <- readPacket ("world-observation-profile-" ++ show profile) offered
    case worldLexicalObservation (worldInputsLexicalSurface observed) of
      Just scaffold | worldObservationProfile scaffold == expected
        , worldObservationFragment scaffold == observationFragment
        , worldObservationImports scaffold == orderedImports
        , isNothing (worldObservationRequestTypes scaffold)
        , isNothing (worldObservationInputType scaffold) -> pure ()
      _ -> fail "World observation decoder lost its issued profile/source/type correlation"
  forM_ [("profile",observationTerm (TInt 2) TNull)
        ,("annotations",observationTerm (TInt 0) (TList [TNull]))
        ,("redundant-annotations",observationTerm (TInt 0) (TList [TNull,TNull]))
        ,("helper-recipe",observationTerm (TInt 0) (TList [TList [TString "unknown",TNull],TNull]))] $ \(label,value) -> do
    offered <- observationPacket value
    requireCorrupt Nothing ("world-observation-invalid-" ++ label) offered
  -- Use the same genuine cold facts as an independent full-read oracle. The
  -- successor carries only its changed lexical block, then returns to the old
  -- root without retaining either descriptor. Compatible alternate captures of
  -- the same immutable predecessor remain valid reconstruction inputs.
  let noInputs = TList [TString "continue-originals",TList [],TList []]
      successor receipt changed = TList [TString "TPCWSUCC6",TBytes receipt,blocks changed,TList [],TList [],TList [],noInputs]
      readSuccessor label before term = do
        let path = work </> (label ++ ".successor.cbor")
        BS.writeFile path (encode term)
        owner <- newExactInputOwner
        readWorldSuccessorWithOwner owner before path
      importedProduct = restorationWithLexical 6 context primary emptyBinding importsRoot
      requireSuccessorCorrupt label before term = do
        outcome <- try (readSuccessor label before term)
        case outcome of
          Left (WorldInputsFailure WorldInputsCorrupt _) -> pure ()
          Left failure -> throwIO failure
          Right _ -> fail ("successor accepted malformed immutable facts: " ++ label)
  -- The canonical Rust HAMT writer selects subsets of genuinely issued
  -- primary facts. Cold admission independently recomputes the complete maps;
  -- these codec parcels are decoder DATA, not new runtime selection authority.
  ownedPrimary <- forM primaryRows $ \(key,reference) -> do
    unit <- worldFixtureField "unit" key >>= \value -> case value of
      TString name -> pure (T.unpack name)
      _ -> fail "primary owner unit is not text"
    name <- worldFixtureField "module" key >>= \value -> case value of
      TString name -> pure (T.unpack name)
      _ -> fail "primary owner module is not text"
    cid <- worldFixtureLink reference
    row <- case [row | row@(TList [TList (TString u:TString n:_),_]) <- base
        , (u,n) == (T.pack unit,T.pack name)] of
      [row] -> pure row
      _ -> fail "primary history lacks one exact transport owner"
    pure ((unit,name),(cid,row))
  unless (length ownedPrimary >= 2) (fail "primary history needs a same-size owner substitution")
  let allPrimary = Map.fromList ownedPrimary
      firstPrimary = Map.fromList (take 1 ownedPrimary)
      secondPrimary = Map.fromList (take 1 (drop 1 ownedPrimary))
      reviseSelection (TMap fields) = TMap (map (\field -> case field of
        (TString "selection",TList (TInt byte:rest)) -> (TString "selection",TList (TInt (byte `xor` 1):rest))
        other -> other) fields)
      reviseSelection _ = error "primary replacement needs an exact binding"
  let (replacementOwner,(oldCID,replacementRow)) = head ownedPrimary
  replacementFact <- worldFixtureBlock blockPairs oldCID >>= \fact -> case fact of
    TList [tag,TList (role:interface:rest),semantic] ->
      pure (TList [tag,TList (role:reviseSelection interface:rest),semantic])
    _ -> fail "primary replacement needs a genuine association"
  let replacementBody = encode replacementFact
  replacementCID <- worldFixtureCID replacementBody
  unless (replacementCID /= oldCID) (fail "primary replacement did not change the scoped binding")
  let replacedPrimary = Map.insert replacementOwner (replacementCID,replacementRow) allPrimary
      selections = [firstPrimary,secondPrimary,Map.empty,allPrimary,allPrimary,replacedPrimary,allPrimary]
      offeredMaps = TList [TList [TList [text unit,text name,TBytes cid]
        | ((unit,name),(cid,_)) <- Map.toAscList selected] | selected <- selections]
  mapParcels <- fixture "world-primary-maps" [offeredMaps] >>= decode >>= \value -> case value of
    TList parcels | length parcels == length selections -> forM parcels (\parcel -> case parcel of
      TList [TBytes root,pairs] -> (,) root <$> decodePairs pairs
      _ -> fail "primary map writer omitted its canonical frontier")
    _ -> fail "primary map writer omitted a history step"
  let rowEdit (unit,name) value = TList [text unit,text name,maybe TNull snd value]
      primaryObservation facts key@(unit,name) =
        (worldHasSelectedPrimary facts key,worldHasSelectedSource facts key
        ,worldOriginalReferenceFor facts (mkModule (stringToUnit unit) (mkModuleName name)))
      changedOwners before after = Set.filter (\key -> fmap fst (Map.lookup key before) /= fmap fst (Map.lookup key after))
        (Set.union (Map.keysSet before) (Map.keysSet after))
  (_,_,_,primaryHistory) <- foldM (\(before,beforeSelection,beforePairs,observed) (index,(selected,(root,mapBlocks))) -> do
    let changed = changedOwners beforeSelection selected
        rowChanges = [rowEdit key (Map.lookup key selected) | key <- Set.toAscList changed
          , fmap snd (Map.lookup key beforeSelection) /= fmap snd (Map.lookup key selected)]
        receipt = restoration 6 context root emptyBinding
    pairs <- reachable [root,emptyBinding,lexical] ((replacementCID,replacementBody):mapBlocks ++ blockPairs)
    let incoming = [(cid,body) | (cid,body) <- pairs,not (Map.member cid (Map.fromList beforePairs))]
        nextPacket edits = TList [TString "TPCWSUCC6",TBytes receipt,blocks incoming,TList edits,TList [],TList [],acquisition]
        label = "primary-history-" ++ show index
    (result,diagnostics) <- captureDiagnostics (readSuccessor label before (nextPacket rowChanges))
    let incremental = worldSuccessorFacts result
    cold <- readPacket (label ++ "-cold") (packet 6 receipt root pairs (map snd (Map.elems selected)) [] acquisition emptyBinding)
    unless (worldInputsIdentityBytes incremental == worldInputsIdentityBytes cold
        && worldInputsCompilerIdentity incremental == worldInputsCompilerIdentity cold
        && worldInputsRetainedCharge incremental == worldInputsRetainedCharge cold
        && all (\key -> primaryObservation incremental key == primaryObservation cold key) (Map.keys allPrimary)
        && all (\key -> worldHasSelectedPrimary incremental key == Map.member key selected) (Map.keys allPrimary)
        && counterValues "world.successor.primary_validation_rows" diagnostics == [toInteger (Set.size changed)]
        && counterValues "world.successor.primary_changed_associations" diagnostics == [toInteger (Set.size changed)]
        && null (counterValues "world.successor.primary_full_validation_rows" diagnostics))
      (fail ("primary delta differs from cold facts, exact charge or bounded work: " ++ label))
    unless (null rowChanges) $ do
      requireSuccessorCorrupt (label ++ "-omitted-row-edit") before (nextPacket (drop 1 rowChanges))
      retry <- worldSuccessorFacts <$> readSuccessor (label ++ "-retry") before (nextPacket rowChanges)
      unless (worldInputsRetainedCharge retry == worldInputsRetainedCharge incremental
          && all (\key -> primaryObservation retry key == primaryObservation incremental key) (Map.keys allPrimary))
        (fail "primary refusal mutated the held predecessor")
    pure (incremental,selected,pairs,(incremental,cold):observed))
    (original,allPrimary,blockPairs,[]) (zip [0 :: Int ..] (zip selections mapParcels))
  -- An unchanged association must reject a semantically changed admitted base
  -- row even though owner counts agree. Retagging strips SOURCE evidence while
  -- retaining genuine captured interface/package bytes for admission.
  let baseOnly = TList [TString "TPCWSUCC6",TBytes product,TList []
        ,TList [rowEdit replacementOwner (Just (oldCID,retag replacementRow))],TList [],TList [],acquisition]
  baseOnlyResult <- try (readSuccessor "primary-base-only-semantic-replacement" original baseOnly)
  case baseOnlyResult of
    Left (WorldInputsFailure WorldInputsCorrupt reason)
      | "world primary transport changed without its semantic association" `isInfixOf` reason -> pure ()
    Left failure -> throwIO failure
    Right _ -> fail "unchanged primary association accepted changed base semantics"
  -- A single-owner canonical HAMT supplies a genuine bucket. Moving its
  -- route or repeating it through child links must refuse in both readers.
  (singleRoot,singleBlocks) <- case mapParcels of
    first:_ -> pure first
    _ -> fail "primary history omitted the canonical single-owner map"
  (singleBits,singlePointer) <- worldFixtureBlock singleBlocks singleRoot >>= \value -> case value of
    TList [TBytes bits,TList [pointer]] -> pure (bits,pointer)
    _ -> fail "single-owner primary HAMT is not one canonical bucket"
  let singleSlot = head [slot | slot <- [0..31],
        (sum [toInteger byte * 256 ^ power | (byte,power) <- zip (BS.unpack (BS.reverse singleBits)) [0 :: Int ..]])
          == 2 ^ (slot :: Int)]
      bitmap slot = BS.dropWhile (== 0) (BS.pack [fromInteger ((2 ^ slot `div` 256 ^ power) `mod` 256) | power <- [3 :: Int,2,1,0]])
      movedBody = encode (TList [TBytes (bitmap ((singleSlot+1) `mod` 32)),TList [singlePointer]])
      childBody = encode (TList [TBytes singleBits,TList [singlePointer]])
  childCID <- worldFixtureCID childBody
  let childLink = TTagged 42 (TBytes (BS.cons 0 childCID))
      repeatedBody = encode (TList [TBytes (BS.singleton 3),TList [childLink,childLink]])
  forM_ [("moved",movedBody,[]),("repeated",repeatedBody,[(childCID,childBody)])] $ \(label,body,extra) -> do
    root <- worldFixtureCID body
    pairs <- reachable [root,emptyBinding,lexical] ((root,body):extra ++ blockPairs)
    let receipt = restoration 6 context root emptyBinding
        offered = TList [TString "TPCWSUCC6",TBytes receipt
          ,blocks [(cid,bytes) | (cid,bytes) <- pairs,not (Map.member cid (Map.fromList blockPairs))]
          ,TList [],TList [],TList [],noInputs]
    requireSuccessorCorrupt ("primary-" ++ label ++ "-subtree") original offered
    requireCorrupt Nothing ("primary-cold-" ++ label ++ "-subtree")
      (packet 6 receipt root pairs (map snd (Map.elems firstPrimary)) [] acquisition emptyBinding)
  putStrLn "primary delta DATA history: 7 steps, 6 mutations, same-size swap, binding replacement, base-only refusal, moved/repeated subtree refusals"

  let unavailablePacket names = do
        let body = encode (TList [TString "TPCWLEX5",TList (map text orderedImports),TNull,TNull
              ,TList [],TList [],TList (map text names)])
        root <- worldFixtureCID body
        pairs <- reachable [primary,emptyBinding,root] ((root,body):blockPairs)
        let receipt = restorationWithLexical 6 context primary emptyBinding root
        pure (packet 6 receipt primary pairs base [] acquisition emptyBinding,successor receipt [(root,body)])
  (lostPacket,lostDelta) <- unavailablePacket ["answer","id"]
  lostCold <- readPacket "unavailable-values" lostPacket
  lostStep <- worldSuccessorFacts <$> readSuccessor "unavailable-values" imported lostDelta
  unless (worldInputsIdentityBytes lostCold == worldInputsIdentityBytes lostStep
      && worldInputsCompilerIdentity lostCold == worldInputsCompilerIdentity lostStep
      && worldInputsCompilerIdentity imported /= worldInputsCompilerIdentity lostStep
      && worldInputsRetainedCharge lostCold == worldInputsRetainedCharge lostStep
      && worldLexicalUnavailableValues (worldInputsLexicalSurface lostStep) == Set.fromList ["answer","id"]
      && Set.null (worldLexicalUnavailableValues (worldInputsLexicalSurface imported)))
    (fail "unavailable value names differ on cold and successor World admission or mutated the previous owner")
  forM_ [("empty",[],"empty unavailable World value selection")
        ,("duplicate",["a","a"],"unordered or repeated unavailable World values")
        ,("unordered",["b","a"],"unordered or repeated unavailable World values")
        ] $ \(label,names,reason) -> do
    (invalid,_) <- unavailablePacket names
    requireCorrupt (Just reason) ("world-unavailable-" ++ label) invalid
  next <- readSuccessor "lexical-delta" original (successor importedProduct [(importsRoot,importsBody)])
  unless (worldInputsIdentityBytes (worldSuccessorFacts next) == worldInputsIdentityBytes imported
      && worldInputsCompilerIdentity (worldSuccessorFacts next) == worldInputsCompilerIdentity imported
      && worldInputsRetainedCharge (worldSuccessorFacts next) == worldInputsRetainedCharge imported
      && worldLexicalImportLines (worldInputsLexicalSurface (worldSuccessorFacts next)) == orderedImports
      && Set.null (worldSuccessorChangedAliases next))
    (fail "successor lexical facts/charge differ from independent full cold admission")
  reverted <- readSuccessor "lexical-revert" (worldSuccessorFacts next) (successor product [(lexical,maybe (error "genuine lexical block absent") id (lookup lexical blockPairs))])
  unless (worldInputsRetainedCharge (worldSuccessorFacts reverted) == worldInputsRetainedCharge original
      && worldInputsIdentityBytes (worldSuccessorFacts reverted) == worldInputsIdentityBytes original
      && worldInputsCompilerIdentity (worldSuccessorFacts reverted) == worldInputsCompilerIdentity original)
    (fail "successor retained retired lexical blocks or predecessor envelopes")
  compatible <- readPacket "compatible-predecessor" originalPacket
  equivalent <- readSuccessor "compatible-frontier" compatible (successor importedProduct [(importsRoot,importsBody)])
  unless (worldInputsIdentityBytes (worldSuccessorFacts equivalent) == worldInputsIdentityBytes imported
      && worldInputsCompilerIdentity (worldSuccessorFacts equivalent) == worldInputsCompilerIdentity imported)
    (fail "compatible independently authenticated frontier changed the next immutable product")
  let withDependencyEdits edits (TList [tag,receipt,changed,primaryEdits,visibleEdits,_,_]) =
        TList [tag,receipt,changed,primaryEdits,visibleEdits,TList edits,acquisition]
      withDependencyEdits _ _ = error "dependency edit control lost its current successor carrier"
      unchangedFacts before after = worldInputsIdentityBytes before == worldInputsIdentityBytes after
        && worldInputsCompilerIdentity before == worldInputsCompilerIdentity after
        && worldInputsRetainedCharge before == worldInputsRetainedCharge after
        && Map.keysSet (worldInputsBindings before) == Map.keysSet (worldInputsBindings after)
  unrelatedDependency <- try (readSuccessor "dependency-without-live-row" original
    (withDependencyEdits [unreferencedDependency] (successor product [])))
  case unrelatedDependency of
    Left (WorldInputsFailure WorldInputsCorrupt reason)
      | "compiler world dependency edits differ from net live row-CID transitions" `isInfixOf` reason -> pure ()
    Left failure -> throwIO failure
    Right _ -> fail "successor accepted dependency custody without a live row-CID transition"
  afterRefusal <- readSuccessor "dependency-refusal-predecessor" original (successor product [])
  unless (unchangedFacts original (worldSuccessorFacts afterRefusal))
    (fail "failed dependency admission mutated its held predecessor")
  requireSuccessorCorrupt "missing-changed-block" original (successor importedProduct [])
  requireSuccessorCorrupt "corrupt-changed-block" original
    (successor importedProduct [(importsRoot,importsBody <> BS.singleton 0)])
  requireSuccessorCorrupt "extra-unreachable-block" original
    (successor product [(importsRoot,importsBody)])
  requireCorrupt (Just "compiler world block child is absent") "world-missing-lexical-root"
    (packet 6 product primary (filter ((/= lexical) . fst) blockPairs) base [] acquisition emptyBinding)
  let unselectedBody = encode (TList [TString "TPCWLEX2",TList [],TList
        [TString "main",TString "NeverSelected",TBytes (BS.replicate 32 0),TBytes (BS.singleton 0x80)],TNull])
  unselectedRoot <- worldFixtureCID unselectedBody
  unselectedPairs <- reachable [primary,emptyBinding,unselectedRoot]
    ((unselectedRoot,unselectedBody):blockPairs)
  requireCorrupt (Just "world declaration facade has no primary selected role") "world-unselected-declaration-facade"
    (packet 6 (restorationWithLexical 6 context primary emptyBinding unselectedRoot)
      primary unselectedPairs base [] acquisition emptyBinding)
  forM_ (take 1 selectedOwners) $ \(unit,name) -> do
    let changed = encode (TList [TString "TPCWLEX2",TList [],TList
          [text unit,text name,TBytes (BS.replicate 32 0),TBytes (BS.singleton 0x80)],TNull])
    changedRoot <- worldFixtureCID changed
    changedPairs <- reachable [primary,emptyBinding,changedRoot] ((changedRoot,changed):blockPairs)
    requireCorrupt (Just "world declaration facade has another selected interface artifact") "world-crossed-declaration-interface"
      (packet 6 (restorationWithLexical 6 context primary emptyBinding changedRoot)
        primary changedPairs base [] acquisition emptyBinding)
    interface <- worldFixturePrimaryInterface blockPairs primary (unit,name)
    let row digest = TList [text unit,text name,TBytes digest,TBytes (encodeDeclarationExports [])]
        requestSurface specs rows = encode (TList [TString "TPCWLEX3",TList [],TNull
          ,TList [TInt 0,text observationFragment,TList (map text specs),TNull],TList rows])
    forM_ [("empty",requestSurface [] [],"empty protected declaration projection")
          ,("duplicate",requestSurface [name] [row interface,row interface],"unordered or repeated protected declaration owners")
          ,("unimported",requestSurface [] [row interface],"declaration facade lacks its protected source import")
          ,("crossed",requestSurface [name] [row (BS.replicate 32 0)],"world declaration facade has another selected interface artifact")
          ,("source-as-join",requestSurface [name] [row interface],"protected declaration facade lacks its selected lexical Join")
          ] $ \(label,body,reason) -> do
      root <- worldFixtureCID body
      pairs <- reachable [primary,emptyBinding,root] ((root,body):blockPairs)
      requireCorrupt (Just reason) ("world-request-facade-" ++ label)
        (packet 6 (restorationWithLexical 6 context primary emptyBinding root)
          primary pairs base [] acquisition emptyBinding)
  (facadeContext,facadePrimary,facadeRows,facadeAcquisition,facadeBlocks) <- case interfaceOnlyParcel of
    Nothing -> pure (context,primary,base,acquisition,blockPairs)
    Just bytes -> do
      (commitment,root,rows,durableParts,pairs,_) <- parcel bytes
      inputs <- sealed durableParts
      pure (commitment,root,rows,inputs,pairs ++ emptyBlocks)
  bindings <- forM facadeRows $ \case
    TList [TList [TString unit,TString name,_,_,_,_,_,_],_] -> do
      let key = (T.unpack unit,T.unpack name)
      binding <- worldFixturePrimaryBinding facadeBlocks facadePrimary key
      pure (key,binding)
    _ -> fail "installed-facade control needs an issued primary row"
  let sourceOnly = [(key,artifact,selection) | (key,(False,artifact,selection)) <- bindings]
      originals = [(key,artifact,selection) | (key,(True,artifact,selection)) <- bindings]
      wrongBinding = "installed declaration facade differs from its selected interface-only binding"
      installed unit name artifact selection = TList [text unit,text name,TBytes artifact,TBytes selection]
      surface lines' rows = encode (TList [TString "TPCWLEX4",TList (map text lines'),TNull,TNull,TList [],TList rows])
      refuseInstalled (label,body,reason) = do
        root <- worldFixtureCID body
        pairs <- reachable [facadePrimary,emptyBinding,root] ((root,body):facadeBlocks)
        requireCorrupt (Just reason) ("world-installed-facade-" ++ label)
          (packet 6 (restorationWithLexical 6 facadeContext facadePrimary emptyBinding root)
            facadePrimary pairs facadeRows [] facadeAcquisition emptyBinding)
  when (isJust interfaceOnlyParcel && null sourceOnly)
    (fail "installed selection mutation needs a genuine interface-only source binding")
  forM_ (take 1 sourceOnly) $ \((unit,name),interface,selection) -> do
    let goodRow = installed unit name interface selection
        imported = "import " ++ name
        missing = "NeverSelected"
    forM_ [("empty",surface [imported] [],"empty installed declaration projection")
          ,("duplicate",surface [imported] [goodRow,goodRow],"unordered or repeated installed declaration owners")
          ,("unimported",surface [] [goodRow],"installed declaration facade lacks its published source import")
          ,("qualified-only",surface ["import qualified " ++ name] [goodRow],"installed declaration facade lacks its published source import")
          ,("absent",surface ["import " ++ missing] [installed unit missing interface selection],"world declaration facade has no primary selected role")
          ,("artifact",surface [imported] [installed unit name (BS.map (xor 1) interface) selection],wrongBinding)
          ,("selection",surface [imported] [installed unit name interface (BS.map (xor 1) selection)],wrongBinding)
          ,("source-role",surface [imported] [goodRow],"protected declaration facade lacks its selected lexical Join")
          ] refuseInstalled
  forM_ (take 1 originals) $ \((unit,name),artifact,selection) ->
    refuseInstalled ("original-role",surface ["import " ++ name] [installed unit name artifact selection],wrongBinding)
  withResidentCompilerScopes [] $ \runScope -> runScope (pure ()) $ \compiler -> scopedRunGhc compiler $ do
    environment <- getSession
    let template = "module LexicalCell where\n{{CELL_IMPORTS}}\n{{CELL_DECLS}}\ncell = do { {{CELL_BODY}} }\n"
    lexicalPlan <- liftIO (analyzeOrderedCellWithFlags (hsc_dflags environment) template (unlines importLines))
      >>= either (liftIO . fail . show) pure
    unless (length (prologueImports (cellPlanPrologue lexicalPlan)) == length orderedImports)
      (liftIO (fail "cell lexical parser lost complete published import statements"))
    owner <- liftIO (newExactInputOwner >>= newWorldInputReader)
    types <- liftIO (readWorldTypeInputs owner environment original selectedOwners) >>= either (liftIO . fail) pure
    unless (Set.fromList selectedOwners `Set.isSubsetOf` Map.keysSet types
        && all (\key -> case Map.lookup key types of
          Just entry | (exactUnit (worldTypeEntryArtifact entry),exactModule (worldTypeEntryArtifact entry)) == key ->
            case worldTypeEntryEvidence entry of
              ModuleInterfaceEvidence proof -> isSourceOriginal (canonicalOrigin proof)
              _ -> False
          _ -> False) selectedOwners)
      (liftIO (fail "demanded primary source input lost its genuine canonical/interface/package owners"))
    missing <- liftIO (readWorldTypeInputs owner environment original [("main","NeverSelectedInContext")])
    case missing of
      Left _ -> pure ()
      Right _ -> liftIO (fail "demanded primary source input invented an unselected association")
  -- One genuine compiled cohort supplies retained home types and the exact
  -- interface oracle for the untrusted lexical export vector.
  exported <- withResidentCompilerScopes [] $ \runScope -> runScope (pure ()) $ \compiler -> scopedRunGhc compiler $ do
    environment <- getSession
    owner <- liftIO (newExactInputOwner >>= newWorldInputReader)
    typeOutcomes <- forM primaryHistory $ \(incremental,cold) -> forM (Map.keys allPrimary) $ \key -> do
      actual <- liftIO (readWorldTypeInputs owner environment incremental [key])
      expected <- liftIO (readWorldTypeInputs owner environment cold [key])
      liftIO $ case (actual,expected) of
        (Left a,Left b) | a == b -> pure False
        (Right a,Right b) | Map.keysSet a == Map.keysSet b
          , Map.map worldTypeEntryArtifact a == Map.map worldTypeEntryArtifact b
          , Map.map worldTypeEntryPackages a == Map.map worldTypeEntryPackages b
          , Right _ <- mergeWorldTypeInputs [] [a,b] -> pure True
        _ -> fail "primary successor TYPE demand differs from independent cold admission"
    let successfulTypes = length (filter id (concat typeOutcomes))
        refusedTypes = length (filter not (concat typeOutcomes))
    liftIO $ do
      unless (successfulTypes >= 3 * Map.size allPrimary && refusedTypes >= Map.size allPrimary)
        (fail "primary TYPE differential history missed successful demands or removals")
      putStrLn ("primary delta TYPE demands: successful=" ++ show successfulTypes ++ "; refused=" ++ show refusedTypes)
    (selectedTypes,selectedDiagnostics) <- liftIO (captureDiagnostics
      (readWorldTypeInputs owner environment original selectedOwners))
    types <- either (liftIO . fail) pure selectedTypes
    (_,warm) <- liftIO (captureDiagnostics (readWorldTypeInputs owner environment original selectedOwners >>= either fail pure))
    liftIO $ unless (null (counterValues "package_proof.sidecar_decodes" selectedDiagnostics)
        && null (counterValues "package_proof.sidecar_decodes" warm)
        && counterValues "package_proof.union_extensions" selectedDiagnostics == [1]
        && counterValues "package_proof.union_extensions" warm == [1])
      (fail "World TYPE selection reparsed admitted package facts or skipped installed-package validation")
    liftIO $ unless (sum [sum (counterValues ("exact_iface_decode_reuse." ++ snd key) warm)
          | key <- selectedOwners] == toInteger (length selectedOwners))
      (fail "World type closure allocated an independent decoder instead of reusing its owner")
    (successorTypes,successorDiagnostics) <- liftIO (captureDiagnostics
      (readWorldTypeInputs owner environment (worldSuccessorFacts next) selectedOwners))
    successorEntries <- either (liftIO . fail) pure successorTypes
    liftIO $ unless (Map.map worldTypeEntryPackages successorEntries == Map.map worldTypeEntryPackages types
        && null (counterValues "package_proof.sidecar_decodes" successorDiagnostics)
        && counterValues "package_proof.union_extensions" successorDiagnostics == [1])
      (fail "unchanged successor rows lost their admitted package facts or their current validation")
    let leaves = [(exactUnit artifact,exactModule artifact)
          | (artifact,_,_) <- scopeInterfaces scope, null (exactRequirements artifact)
          , (exactUnit artifact,exactModule artifact) `elem` selectedOwners]
    liftIO $ unless (not (null leaves)) (fail "partial demand control needs an actual leaf type owner")
    forM_ leaves $ \key -> do
      partial <- liftIO (readWorldTypeInputs owner environment original [key]) >>= either (liftIO . fail) pure
      liftIO $ unless (Map.keysSet partial == Set.singleton key)
        (fail "one leaf type demand widened to unrelated selected primary rows")
    empty <- liftIO (readWorldTypeInputs owner environment original []) >>= either (liftIO . fail) pure
    liftIO $ unless (Map.null empty) (fail "empty type demand widened to available primary rows")
    hydrated <- liftIO (hydrateExactScope environment
      [(worldTypeEntryArtifact entry,worldTypeEntryInterface entry) | entry <- Map.elems types])
    setSession hydrated
    when (("main","CanonicalSource") `elem` selectedOwners) $ liftIO $ do
      dependency <- maybe (fail "TYPE hydration lost its defining dependency HMI") pure
        (lookupHpt (hsc_HPT hydrated) (mkModuleName "CanonicalDependency"))
      facade <- maybe (fail "TYPE hydration lost its reexporting HMI") pure
        (lookupHpt (hsc_HPT hydrated) (mkModuleName "CanonicalSource"))
      retained <- case [owner | owner <- typeEnvTyCons (md_types (hm_details dependency))
          , occNameString (nameOccName (tyConName owner)) == "Retained"] of
        [owner] -> pure owner
        _ -> fail "TYPE hydration did not resolve the actual Retained definition"
      constructor <- case tyConDataCons retained of
        [constructor] -> pure constructor
        _ -> fail "TYPE hydration changed the retained datatype definition"
      let exported = concatMap availNames (mi_exports (hm_iface facade))
          definingOwner = nameModule_maybe (tyConName retained)
      unless (definingOwner == Just (mkModule (stringToUnit "main") (mkModuleName "CanonicalDependency"))
          && tyConName retained `elem` exported && dataConName constructor `elem` exported
          && case dataConOrigArgTys constructor of
            [field] -> eqType (scaledThing field) intTy
            _ -> False)
        (fail "TYPE hydration lost the genuine reexport Names or defining constructor field")
    setSession environment
    freshFinder <- liftIO initFinderCache
    let unavailable unit = unit {unitImportDirs=[PackageText.pack (work </> "absent-package-root")]}
        units = (hsc_units environment) {unitInfoMap=mapUniqMap unavailable (unitInfoMap (hsc_units environment))}
        changed = environment {hsc_unit_env=ue_setUnits units (hsc_unit_env environment),hsc_FC=freshFinder}
    liftIO $ unless (any (not . null . packageInterfaces . worldTypeEntryPackages) (Map.elems types))
      (fail "World package mismatch control needs a genuine recorded package root")
    (mismatch,mismatchDiagnostics) <- liftIO (captureDiagnostics
      (readWorldTypeInputs owner changed original selectedOwners))
    liftIO $ unless (null (counterValues "package_proof.sidecar_decodes" mismatchDiagnostics)
        && counterValues "package_proof.union_extensions" mismatchDiagnostics == [1])
      (fail "changed package selection bypassed validation or reparsed retained facts")
    case mismatch of
      Left _ -> pure ()
      Right _ -> liftIO (fail "World type closure accepted a different current package selection")
    liftIO $ forM (Map.toAscList types) $ \(key,entry) -> do
      exports <- interfaceExports hydrated (worldTypeEntryInterface entry)
      pure (key,exports)
  forM_ (take 1 exported) $ \(key@(unit,name),exports) -> do
    interface <- worldFixturePrimaryInterface blockPairs primary key
    let surface values = encode (TList [TString "TPCWLEX2",TList [],TList
          [text unit,text name,TBytes interface,TBytes (encodeDeclarationExports values)],TNull])
        changedExports = case exports of
          first:rest -> first {exportHead=(exportHead first) {exportModule="Foreign.Declaration"}}:rest
          [] -> error "lexical export refusal needs a genuine nonempty interface"
    unless (not (null exports)) (fail "lexical export oracle must be nonempty")
    forM_ [("exact",reverse exports,True),("omitted",[],False),("foreign",changedExports,False)
          ,("duplicate",exports ++ take 1 exports,False)] $ \(label,offered,accept) -> do
      let body = surface offered
      root <- worldFixtureCID body
      pairs <- reachable [primary,emptyBinding,root] ((root,body):blockPairs)
      facts <- readPacket ("world-lexical-exports-" ++ label)
        (packet 6 (restorationWithLexical 6 context primary emptyBinding root)
          primary pairs base [] acquisition emptyBinding)
      withResidentCompilerScopes [] $ \runScope -> runScope (pure ()) $ \compiler -> scopedRunGhc compiler $ do
        environment <- getSession
        worker <- liftIO newExactInputOwner
        -- Remove original-image retention to isolate the primary decoder.
        liftIO (commitWorldInputRetention worker emptyWorldPayloads 0 (pure ()))
        primaryDecoder <- liftIO (newWorldPrimaryDecoder worker facts)
        owner <- liftIO (newWorldAdmissionReader observationPackageSource worker primaryDecoder)
        result <- liftIO (hydrateWorldDeclarationInputs owner (PrivateDeclarationInputs emptyHydratedInterfaceClosure) environment facts)
        liftIO $ case result of
          Right (current,_,[verified]) | accept
            , (exactUnit (verifiedWorldDeclarationInterface verified),exactModule (verifiedWorldDeclarationInterface verified)) == key
            , verifiedWorldDeclarationExports verified == normalizeDeclarationExports exports -> do
                let select reader = captureDiagnostics (readWorldTypeInputs reader current facts [key] >>= either fail pure)
                (entries,warm) <- select owner
                requireUserError "warm interface custody" "captured interface token differs from requested seal" $
                  readCapturedExactIfaceArtifacts (worldIfaceDecoder owner) (const (pure (captureArtifactBytes BS.empty)))
                    current (map worldTypeEntryArtifact (Map.elems entries))
                (_,cold) <- newWorldInputReader worker >>= select
                (_,retained) <- newWorldAdmissionReader observationPackageSource worker primaryDecoder >>= select
                other <- newExactInputOwner
                (_,replaced) <- newWorldAdmissionReader observationPackageSource other primaryDecoder >>= select
                let names = hsc_NC current
                fresh <- newMVar =<< readMVar (nsNames names)
                let changedIssuer = current {hsc_NC=names {nsNames=fresh}}
                changedReader <- newWorldAdmissionReader observationPackageSource worker primaryDecoder
                (_,changed) <- captureDiagnostics (readWorldTypeInputs changedReader changedIssuer facts [key] >>= either fail pure)
                unless (Map.member key entries && counterValues "package_proof.union_extensions" warm == [1]
                    && counterValues "package_proof.union_extensions" retained == [1])
                  (fail "declaration reuse skipped the receiving package selection")
                forM_ (Map.keys entries) $ \(_,name) -> unless
                  (counterValues ("exact_iface_decode_reuse." ++ name) warm == [1]
                    && null (counterValues ("exact_iface_read_calls." ++ name) warm)
                    && counterValues ("exact_iface_read_calls." ++ name) cold == [1]
                    && counterValues ("exact_iface_decode_reuse." ++ name) retained == [1]
                    && counterValues ("exact_iface_read_calls." ++ name) changed == [1]
                    && counterValues ("exact_iface_read_calls." ++ name) replaced == [1])
                  (fail ("primary decode crossed a worker or NameCache boundary, or missed reuse for " ++ name))
          Left _ | not accept -> pure ()
          _ -> fail ("World lexical export authentication disagreed with actual interface: " ++ label)
  -- Reordering physical rows/blocks does not change the three compiler roots.
  reordered <- readPacket "world-v6-reordered" (packet 6 product primary (reverse blockPairs) (reverse base) [] acquisition emptyBinding)
  unless (worldInputsIdentityBytes reordered == worldInputsIdentityBytes original
      && worldInputsCompilerIdentity reordered == worldInputsCompilerIdentity original)
    (fail "physical cold order changed the fixed logical world identity")
  emptyPairs <- reachable [emptyPrimary,emptyBinding,lexical] emptyBlocks
  let emptyProduct = restoration 6 emptyContext emptyPrimary emptyBinding
      emptyPacket = packet 6 emptyProduct emptyPrimary emptyPairs [] [] emptyAcquisition emptyBinding
  emptyWorld <- readPacket "world-v6-empty" emptyPacket
  unless (worldInputsPrimaryIsEmpty emptyWorld && not (worldInputsSamePrimary original emptyWorld)
      && worldInputsSamePrimary original (worldSuccessorFacts next))
    (fail "primary inheritance does not follow the selected association root")
  -- The genuine acquisition includes more available custody than this empty
  -- Context selects. Closed endpoints prove passive images are never read,
  -- and equal charges prove their bodies are not retained under the world.
  let passiveAcquisition = case acquisition of
        TList [tag,TList arenas,images] -> TList [tag,TList
          [TList [TString (T.pack ("/proc/2147483647/fd/" ++ show index)),extent]
          | (index,TList [_,extent]) <- zip [0 :: Int ..] arenas],images]
        _ -> error "genuine world acquisition omitted its owned arenas"
  passive <- readPacket "world-v6-empty-passive-custody"
    (packet 6 emptyProduct emptyPrimary emptyPairs [] [] passiveAcquisition emptyBinding)
  unless (worldInputsIdentityBytes passive == worldInputsIdentityBytes emptyWorld
      && worldInputsCompilerIdentity passive == worldInputsCompilerIdentity emptyWorld
      && worldInputsRetainedCharge passive == worldInputsRetainedCharge emptyWorld
      && worldInputsPrimaryIsEmpty passive && Map.null (worldInputsBindings passive))
    (fail "passive available images changed empty selected world facts or custody")
  requireCorrupt (Just "world interface row lacks one exact owned input image") "world-selected-image-missing"
    (packet 6 product primary blockPairs base [] emptyAcquisition emptyBinding)
  withResidentCompilerScopes [] $ \runScope -> runScope (pure ()) $ \compiler -> scopedRunGhc compiler $ do
    environment <- getSession
    owner <- liftIO (newExactInputOwner >>= newWorldInputReader)
    result <- liftIO (readWorldTypeInputs owner environment passive selectedOwners)
    case result of
      Left _ -> pure ()
      Right _ -> liftIO (fail "World type closure widened from selected primary into broader custody")
  expectedPrimary <- worldPrimaryChargeOracle primary blockPairs
  let TList [_,TList _,TList images] = acquisition
  parts <- concat <$> forM images (\image -> case image of
    TList [_,_,_,_,TList values] -> forM values $ \part -> case part of
      TList [_,TString path,_,length,_,_] -> (,) path <$> unsigned length
      _ -> fail "world charge oracle needs exact image part lengths"
    _ -> fail "world charge oracle needs actual images")
  emptyNode <- maybe (fail "empty binding node is absent") pure (lookup emptyBinding blockPairs)
  lexicalBody <- maybe (fail "actual lexical surface block is absent") pure (lookup lexical blockPairs)
  let uniqueParts = Map.fromList parts
      (primaryBytes,primaryEntries) = expectedPrimary
      -- The receiver retains row parts, source bytes and the authenticated
      -- graph, independently of the disposable transport envelope.
      rawBytes = sum (Map.elems uniqueParts) + toInteger (BS.length sources)
      rowMetadata (TList [TList [unit,name,path,sha,TList requirements,packages,packageSha,TList (role:proof)],image]) =
        let extra = case proof of
              [certificate,certificateSha,TNull,TNull] -> [certificate,certificateSha]
              [certificate,certificateSha,core,coreSha] -> [certificate,certificateSha,core,coreSha]
              [] -> []
              _ -> error "row charge oracle needs one closed role"
            paths = [path,sha,packages,packageSha] ++ extra
            textBytes (TString value) = BS.length (TE.encodeUtf8 value)
            textBytes _ = error "row charge oracle needs path/seal text"
            order (TList [TString u,TString n]) = (u,n)
            order _ = error "row charge oracle needs exact requirements"
            semantic = TList [unit,name,TBytes producer,image,role,TList (sortOn order requirements)]
        in toInteger (sum (map textBytes paths) + BS.length (encode semantic))
      rowMetadata _ = error "row charge oracle needs genuine transport rows"
      rowBytes = sum (map rowMetadata base)
      frontierBytes = sum [toInteger (BS.length cid + BS.length body)
        + 38 * toInteger (Set.size (Set.fromList (links term)))
        | (cid,body) <- blockPairs,Right (remaining,term) <- [deserialiseFromBytes decodeTerm (BL.fromStrict body)]
        ,BL.null remaining]
      -- The retained demand scope reserves the encoded binding basis again.
      expectedCharge = (rawBytes + 2 * toInteger (BS.length emptyNode) + primaryBytes
          + toInteger (BS.length lexicalBody) + rowBytes + frontierBytes
        ,Map.size uniqueParts + 2 + primaryEntries + length base + length blockPairs)
  unless (worldInputsRetainedCharge original == expectedCharge)
    (fail ("three-root known backing/record charge differs from independent DATA census: "
      ++ show (worldInputsRetainedCharge original,expectedCharge)))
  forM_ ([("drop",tail base),("retag",replaceFirst (retag (head base)) base)
         ,("requires",replaceFirst (changeRequires (head base)) base)]
         ++ [("valid-swap",replaceFirst (last base) base) | length base > 1]) $ \(label,changed) ->
    requireCorrupt Nothing ("world-base-" ++ label) (packet 6 product primary blockPairs changed [] acquisition emptyBinding)
  requireCorrupt (Just "compiler world visible input census differs from occurrence facts") "world-unreferenced-visible"
    (packet 6 product primary blockPairs base base acquisition emptyBinding)
  requireCorrupt (Just "compiler world primary census differs from admitted base inputs") "world-unreferenced-base"
    (packet 6 emptyProduct emptyPrimary emptyPairs base [] acquisition emptyBinding)
  forM_ [2,3,4,5] $ \version -> do
    requireCorrupt Nothing ("old-descriptor-v" ++ show version)
      (packet version product primary blockPairs base [] acquisition emptyBinding)
    requireCorrupt Nothing ("old-restoration-v" ++ show version)
      (packet 6 (restoration version context primary emptyBinding) primary blockPairs base [] acquisition emptyBinding)
  forM_ [4,5 :: Int] $ \version ->
    requireSuccessorCorrupt ("old-successor-v" ++ show version) original
      (TList [TString (T.pack ("TPCWSUCC" ++ show version)),TBytes product,blocks [],TList [],TList [],noInputs])
  let oldBindings = encode (TList [TString "TPCWBIND3",TInt 0,TBytes emptyBinding])
      oldBindingPacket = case originalPacket of
        TList fields -> TList (take 8 fields ++ [TBytes oldBindings] ++ drop 9 fields)
        _ -> error "world binding control lost its actual carrier"
  requireCorrupt (Just "unsupported compiler world bindings") "old-occurrence-tag3" oldBindingPacket
  -- Mutate actual root blocks, then rebind the portable product. CID validation
  -- must reject body/digest/codec changes even under a self-consistent SHA ID.
  rootBody <- maybe (fail "selected primary root is absent") pure (lookup primary blockPairs)
  let replaceBlock old cid body pairs = [(if key == old then cid else key,if key == old then body else bytes) | (key,bytes) <- pairs]
      malformed = [("body",primary,rootBody <> BS.singleton 0,"compiler world block CID differs from its body")
        ,("digest",BS.init primary <> BS.singleton (BS.last primary `xor` 1),rootBody,"compiler world block CID differs from its body")
        ,("codec",BS.take 1 primary <> BS.singleton 0x55 <> BS.drop 2 primary,rootBody,"unsupported compiler world root CID")
        ,("hash-family",BS.pack [1,0x71,0x12,32] <> SHA.hash rootBody,rootBody,"unsupported compiler world root CID")
        ,("version",BS.singleton 0 <> BS.drop 1 primary,rootBody,"unsupported compiler world root CID")
        ,("noncanonical-varint",BS.pack [0x81,0] <> BS.drop 1 primary,rootBody,"unsupported compiler world root CID")
        ,("trailing",primary <> BS.singleton 0,rootBody,"unsupported compiler world root CID")
        ,("truncated",BS.init primary,rootBody,"unsupported compiler world root CID")]
  forM_ malformed $ \(label,cid,body,reason) -> requireCorrupt (Just reason) ("world-block-" ++ label)
    (packet 6 (restoration 6 context cid emptyBinding) cid (replaceBlock primary cid body blockPairs) base [] acquisition emptyBinding)
  rootTerm <- decode rootBody
  -- The first parcel CID correlates Rust's full World; it has no compiler block.
  unless (not (any ((== context) . fst) blockPairs))
    (fail "compiler frontier unexpectedly exported the opaque runtime Context")
  requireCorrupt (Just "world restoration differs from captured source, profile, context or roots")
    "world-altered-projection-commitment"
    (packet 6 product emptyPrimary blockPairs base [] acquisition emptyBinding)
  independent <- readPacket "world-second-acquisition" originalPacket
  unless (worldInputsIdentityBytes independent == worldInputsIdentityBytes original
      && worldInputsCompilerIdentity independent == worldInputsCompilerIdentity original
      && worldInputsRetainedCharge independent == worldInputsRetainedCharge original)
    (fail "independent selected-primary acquisition lost exact logical facts or known charge")
  unless (not (any ((== hamtRoot) . fst) blockPairs))
    (fail "extra/missing-root controls require an independent actual String HAMT")
  extraRoot <- maybe (fail "String HAMT fixture omitted root") pure (lookup hamtRoot hamtBlocks)
  requireCorrupt (Just "duplicate compiler world block CID") "world-duplicate-block"
    (packet 6 product primary (head blockPairs:blockPairs) base [] acquisition emptyBinding)
  requireCorrupt (Just "compiler world frontier contains unreachable blocks") "world-extra-block"
    (packet 6 product primary ((hamtRoot,extraRoot):blockPairs) base [] acquisition emptyBinding)
  child <- case links rootTerm of
    value:_ | value /= primary -> pure value
    _ -> fail "genuine selected primary fixture needs an actual child"
  requireCorrupt (Just "compiler world block child is absent") "world-missing-primary-child"
    (packet 6 product primary (filter ((/= child) . fst) blockPairs) base [] acquisition emptyBinding)
  -- Each compiler root independently participates in frontier validation.
  forM_ [("primary",hamtRoot,emptyBinding,"primary context root block is absent")
        ,("occurrence",primary,hamtRoot,"compiler world block child is absent")] $ \(label,selected,occurrence,rootMissing) -> do
    let receipt = restoration 6 context selected occurrence
    requireCorrupt (Just rootMissing) ("world-missing-" ++ label ++ "-root")
      (packet 6 receipt selected blockPairs base [] acquisition occurrence)
    combined <- reachable [selected,occurrence,lexical] (blockPairs ++ hamtBlocks)
    hamtBody <- maybe (fail "String HAMT root omitted") pure (lookup hamtRoot hamtBlocks)
    actualChild <- decode hamtBody >>= \term -> case links term of
      value:_ -> pure value
      _ -> fail "128-entry actual HAMT must provide a child before omission control"
    requireCorrupt (Just "compiler world block child is absent") ("world-missing-" ++ label ++ "-child")
      (packet 6 receipt selected (filter ((/= actualChild) . fst) combined) base [] acquisition occurrence)
  selectedRows <- worldFixtureHamtRows blockPairs primary
  forM_ (take 1 selectedRows) $ \(_,reference) -> do
    factCID <- worldFixtureLink reference
    fact <- worldFixtureBlock blockPairs factCID
    case fact of
      TList [TString "TPCWPRIMARY3",binding,semantic@(TList (_:semanticFields))] -> do
        let changedSemantic = TList (TString "other-unit":semanticFields)
        TList (_:interface:_) <- pure binding
        let binder name = TList [TString "value",TString name,TNull]
            group ordinal binders = TList [TInt ordinal,TList binders]
            first = group 1 [binder "a"]
            alter groups = TList [TString "TPCWPRIMARY3",TList [TInt 2,interface,interface,TList groups],semantic]
        forM_ [("empty-fragment-group",alter [group 2 []])
              ,("repeated-fragment-symbol",alter [first,group 2 [binder "a"]])
              ,("repeated-fragment-ordinal",alter [first,group 1 [binder "b"]])
              ,("unsorted-fragment-ordinals",alter [first,group 0 [binder "b"]])
              ,("old-primary-product",TList [TString "TPCWPRIMARY2",binding,semantic])
              ,("primary-binding-role",TList [TString "TPCWPRIMARY3",TList [TInt 2],semantic])
              ,("primary-semantic-owner",TList [TString "TPCWPRIMARY3",binding,changedSemantic])] $ \(label,changed) -> do
          (roots,changedPairs) <- rewriteWorldFixtureBlock factCID changed [primary,emptyBinding,lexical] blockPairs
          case roots of
            [selected,occurrences,surface] | surface == lexical ->
              requireCorrupt Nothing label
                (packet 6 (restoration 6 context selected occurrences) selected changedPairs base [] acquisition occurrences)
            _ -> fail "selected primary mutation lost its three compiler roots"
      _ -> fail "genuine selected primary omitted its typed product"
  let paths = Set.toAscList (Set.fromList [path | TList [_,_,_,_,TList values] <- images,TList [_,TString path,_,_,_,_] <- values])
      aliases = Map.fromList [(path,T.pack (work </> ("absent-world-alias-" ++ show i))) | (i,path) <- zip [0 :: Int ..] paths]
      relocate (TString value) = TString (Map.findWithDefault value value aliases)
      relocate (TList values) = TList (map relocate values)
      relocate other = other
  aliased <- readPacket "world-v6-alias-stable"
    (packet 6 product primary blockPairs (map relocate base) [] (relocate acquisition) emptyBinding)
  unless (worldInputsIdentityBytes aliased == worldInputsIdentityBytes original
      && worldInputsCompilerIdentity aliased == worldInputsCompilerIdentity original)
    (fail "physical receiving aliases changed logical world identity")
  forM_ (Map.elems aliases) $ \path -> do
    exists <- doesFileExist (T.unpack path)
    unless (not exists) (fail "captured package control requires absent physical aliases")
  withResidentCompilerScopes [] $ \runScope -> runScope (pure ()) $ \compiler -> scopedRunGhc compiler $ do
    environment <- getSession
    owner <- liftIO (newExactInputOwner >>= newWorldInputReader)
    captured <- liftIO (readWorldTypeInputs owner environment aliased selectedOwners)
    case captured of
      Left reason -> liftIO (fail ("captured package/owning-interface authentication failed for absent receiving aliases: " ++ reason))
      Right closure -> unless
        (Set.fromList selectedOwners `Set.isSubsetOf` Map.keysSet closure
          && all (\key -> case Map.lookup key closure of
            Just entry -> (exactUnit (worldTypeEntryArtifact entry),exactModule (worldTypeEntryArtifact entry)) == key
            Nothing -> False) selectedOwners)
        (liftIO (fail "captured package authentication lost a demanded owner after alias relocation"))
  where
    unsigned (TInt value) | value >= 0 = pure (toInteger value)
    unsigned (TInteger value) | value >= 0 = pure value
    unsigned _ = fail "world fixture extent/length must be unsigned"
    rawHex [] = pure BS.empty
    rawHex (a:b:rest) = case readHex [a,b] of
      [(byte,"")] -> BS.cons byte <$> rawHex rest
      _ -> fail "genuine producer has malformed SHA"
    rawHex _ = fail "genuine producer has an odd SHA length"
-- These helpers inspect genuine producer DATA for oracle preconditions. They
-- do not construct roles, publication owners or service-world authority.
worldFixtureTerm :: BS.ByteString -> IO Term
worldFixtureTerm bytes = case deserialiseFromBytes decodeTerm (BL.fromStrict bytes) of
  Right (remaining,value) | BL.null remaining -> pure value
  _ -> fail "world fixture needs one complete CBOR term"

worldFixtureBlock :: [(BS.ByteString,BS.ByteString)] -> BS.ByteString -> IO Term
worldFixtureBlock pairs cid = maybe (fail "world fixture omitted its actual block") worldFixtureTerm (lookup cid pairs)

worldFixtureLink :: Term -> IO BS.ByteString
worldFixtureLink (TTagged 42 (TBytes bytes)) | not (BS.null bytes),BS.head bytes == 0 = pure (BS.tail bytes)
worldFixtureLink _ = fail "world fixture needs an actual tagged CID"

worldFixtureField :: String -> Term -> IO Term
worldFixtureField name (TMap fields) = maybe (fail ("world fixture omitted field " ++ name)) pure (lookup (TString (T.pack name)) fields)
worldFixtureField _ _ = fail "world fixture needs its descriptor map"

worldFixturePrimaryInterface :: [(BS.ByteString,BS.ByteString)] -> BS.ByteString
  -> (String,String) -> IO BS.ByteString
worldFixturePrimaryInterface pairs primary owner = do
  (_,artifact,_) <- worldFixturePrimaryBinding pairs primary owner
  pure artifact

worldFixturePrimaryBinding :: [(BS.ByteString,BS.ByteString)] -> BS.ByteString
  -> (String,String) -> IO (Bool,BS.ByteString,BS.ByteString)
worldFixturePrimaryBinding pairs primary (unit,name) = do
  selected <- worldFixtureHamtRows pairs primary
  bindings <- fmap concat $ forM selected $ \(owner,reference) -> do
    actualUnit <- worldFixtureField "unit" owner
    actualModule <- worldFixtureField "module" owner
    if (actualUnit,actualModule) /= (TString (T.pack unit),TString (T.pack name)) then pure [] else do
      fact <- worldFixtureLink reference >>= worldFixtureBlock pairs
      case fact of
        TList [TString "TPCWPRIMARY3",TList (TInt kind:interface:_),_] -> do
          (artifact,selection) <- worldValueBindingOrder interface
          pure [(kind `elem` [1,2],artifact,selection)]
        _ -> fail "lexical control needs an actual selected primary variant"
  case bindings of
    [binding] -> pure binding
    _ -> fail "lexical control needs one actual selected interface binding"

worldFixtureHamtRows :: [(BS.ByteString,BS.ByteString)] -> BS.ByteString -> IO [(Term,Term)]
worldFixtureHamtRows pairs root = worldFixtureBlock pairs root >>= \term -> case term of
  TList [TBytes _,TList pointers] -> concat <$> forM pointers (\pointer -> case pointer of
    TList bucket -> forM bucket $ \entry -> case entry of
      TList [TBytes key,value] -> do
        decoded <- worldFixtureTerm key
        case decoded of
          TList [fact] -> pure (fact,value)
          _ -> fail "world fixture needs its exact SnapshotKey wrapper"
      _ -> fail "world fixture needs exact HAMT key/value pairs"
    _ -> worldFixtureLink pointer >>= worldFixtureHamtRows pairs)
  _ -> fail "world fixture needs its actual HAMT node"

-- Rehash negative fixture DATA along actual parent links. Unchanged bodies
-- retain their producer CIDs; only this mutation path gets new test addresses.
rewriteWorldFixtureBlock :: BS.ByteString -> Term -> [BS.ByteString] -> [(BS.ByteString,BS.ByteString)]
  -> IO ([BS.ByteString],[(BS.ByteString,BS.ByteString)])
rewriteWorldFixtureBlock target replacement roots pairs = do
  memo <- newIORef Map.empty
  let encode = toStrictByteString . encodeTerm
      visit cid = do
        done <- readIORef memo
        case Map.lookup cid done of
          Just (actual,_) -> pure actual
          Nothing -> do
            body <- maybe (fail "world mutation omitted an actual reachable body") pure (lookup cid pairs)
            original <- worldFixtureTerm body
            changed <- rewrite (if cid == target then replacement else original)
            let bytes = encode changed
            actual <- if bytes == body then pure cid else worldFixtureCID bytes
            modifyIORef' memo (Map.insert cid (actual,bytes))
            pure actual
      rewrite tagged@(TTagged 42 _) = do
        child <- worldFixtureLink tagged
        actual <- visit child
        pure (TTagged 42 (TBytes (BS.cons 0 actual)))
      rewrite (TList values) = TList <$> mapM rewrite values
      rewrite (TMap fields) = TMap <$> mapM (\(key,value) -> (,) <$> rewrite key <*> rewrite value) fields
      rewrite value = pure value
  actualRoots <- mapM visit roots
  actualPairs <- Map.elems <$> readIORef memo
  exact <- worldFixtureReachableBlocks actualRoots actualPairs
  pure (actualRoots,exact)

-- Independent recomputation from the genuine parcel's raw CBOR terms. This
-- neither invokes the typed receiver fold nor issues any selection authority.
worldPrimaryCoverage :: Maybe [String] -> BS.ByteString -> [(BS.ByteString,BS.ByteString)] -> IO ()
worldPrimaryCoverage published root pairs = do
  rows <- worldFixtureHamtRows pairs root
  originals <- forM rows $ \(owner,reference) -> do
    unit <- worldFixtureField "unit" owner
    name <- worldFixtureField "module" owner
    fact <- worldFixtureLink reference >>= worldFixtureBlock pairs
    case fact of
      TList [TString "TPCWPRIMARY3",TList (TInt kind:bindings),TList [actualUnit,actualName,_,_,_,_]]
        | (unit,name) == (actualUnit,actualName)
        , (kind == 0 && length bindings == 1) || (kind == 1 && length bindings == 2)
          || (kind == 2 && length bindings == 3) -> do
            forM_ (take 2 bindings) $ \binding -> forM_ ["artifact","selection"] $ \field -> do
              value <- worldFixtureField field binding
              case value of
                TList bytes | length bytes == 32,all validByte bytes -> pure ()
                _ -> fail "selected primary binding omitted its fixed artifact/scope identity"
            pure [T.unpack moduleName | kind `elem` [1,2],TString moduleName <- [name]]
      _ -> fail "selected primary key, variant and semantic row disagree"
  unless (not (null rows)) (fail "selected primary coverage requires actual rows")
  forM_ published $ \expected -> unless (Set.fromList expected `Set.isSubsetOf` Set.fromList (concat originals))
    (fail "genuine published fixture omitted a requested selected Original")
  where validByte (TInt byte) = byte >= 0 && byte <= 255
        validByte _ = False

-- Independent encoded-backing/record census over the compiler projection only.
worldPrimaryChargeOracle :: BS.ByteString -> [(BS.ByteString,BS.ByteString)] -> IO (Integer,Int)
worldPrimaryChargeOracle root pairs = do
  let visit seen [] rows = pure (seen,rows)
      visit seen (cid:rest) rows | Set.member cid seen = visit seen rest rows
      visit seen (cid:rest) rows = do
        term <- worldFixtureBlock pairs cid
        pointers <- case term of
          TList [TBytes _,TList pointers] -> pure pointers
          _ -> fail "primary charge oracle needs an actual HAMT node"
        (children,entries) <- foldM (\(children,entries) pointer -> case pointer of
          TTagged 42 _ -> do
            child <- worldFixtureLink pointer
            pure (child:children,entries)
          TList bucket -> do
            values <- forM bucket $ \entry -> case entry of
              TList [TBytes _,reference] -> worldFixtureLink reference
              _ -> fail "primary charge oracle needs actual HAMT rows"
            pure (children,values ++ entries)
          _ -> fail "primary charge oracle needs an actual HAMT pointer") ([],[]) pointers
        visit (Set.insert cid seen) (children ++ rest) (entries ++ rows)
      size cid = maybe (fail "primary charge oracle omitted a block") (pure . toInteger . BS.length) (lookup cid pairs)
  (nodes,rows) <- visit Set.empty [root] []
  bytes <- sum <$> mapM size (Set.toList nodes ++ rows)
  retained <- forM rows $ \cid -> worldFixtureBlock pairs cid >>= \case
    TList [TString "TPCWPRIMARY3",TList [TInt 2,_,_,TList groups],_] -> do
      members <- forM groups $ \case
        TList [_,TList binders] | not (null binders) -> pure (length binders)
        _ -> fail "fragment charge oracle lacks a nonempty native coordinate"
      pure (length groups + sum members)
    _ -> pure 0
  pure (bytes,Set.size nodes + 3 * length rows + sum retained)

-- The positive parcel comes from the actual Rust Materializer, and each
-- negative changes those owned node bytes before issuing a new content address.
-- These are DATA controls for the production HAMT fold, never rooted worlds.
worldHamtControls :: BS.ByteString -> [(BS.ByteString,BS.ByteString)] -> IO ()
worldHamtControls root blocks = do
  actual <- readWorldStringMap root blocks
  let expected = Map.fromList [("fact-" ++ show n,"value-" ++ show n) | n <- [0 :: Int ..127]]
  unless (actual == expected) (fail "HAMT reader lost independently materialized String facts")
  let rootBody = case lookup root blocks of Just bytes -> bytes; _ -> error "genuine HAMT root missing"
      encode = toStrictByteString . encodeTerm
      term bytes = case deserialiseFromBytes decodeTerm (BL.fromStrict bytes) of
        Right (remaining,value) | BL.null remaining -> pure value
        _ -> fail "genuine HAMT node is not one CBOR value"
      replace old cid body = [(if key == old then cid else key,if key == old then body else bytes)
        | (key,bytes) <- blocks]
      refused label expectedReason cid pairs = do
        exact <- worldFixtureReachableBlocks [cid] pairs
        result <- try (readWorldStringMap cid exact) :: IO (Either WorldInputsFailure (Map.Map String String))
        case result of
          Left (WorldInputsFailure WorldInputsCorrupt reason)
            | reason == expectedReason || (show expectedReason `isInfixOf` reason) -> pure ()
          Left failure -> fail (label ++ " refused for another reason: " ++ show failure)
          Right _ -> fail (label ++ " accepted a malformed HAMT")
      mutate label reason value = do
        let body = encode value
        cid <- worldFixtureCID body
        refused label reason cid (replace root cid body)
  original <- term rootBody
  (bitmap,pointers) <- case original of
    TList [TBytes bits,TList values] | not (null values) -> pure (bits,values)
    _ -> fail "actual Materializer root is not a nonempty V3 HAMT node"
  let leafIndexes = [i | (i,TList (_:_)) <- zip [0 :: Int ..] pointers]
  leafIndex <- case leafIndexes of i:_ -> pure i; _ -> fail "HAMT fixture needs an actual inline bucket"
  bucket <- case pointers !! leafIndex of TList values -> pure values; _ -> error "checked HAMT bucket disappeared"
  entry <- case bucket of value:_ -> pure value; _ -> error "checked HAMT entry disappeared"
  (key,value) <- case entry of TList [TBytes key,initial] -> pure (key,initial); _ -> fail "actual HAMT leaf is not a byte-key pair"
  let node values = TList [TBytes bitmap,TList values]
      changeBucket entries = node (take leafIndex pointers ++ TList entries : drop (leafIndex+1) pointers)
  mutate "node arity" "invalid compiler world tuple" (TList [TBytes bitmap,TList pointers,TNull])
  mutate "bitmap leading zero" "invalid compiler world HAMT bitmap" (TList [TBytes (BS.cons 0 bitmap),TList pointers])
  mutate "bitmap width" "invalid compiler world HAMT bitmap" (TList [TBytes (BS.pack [1,0,0,0,0]),TList pointers])
  mutate "bitmap count" "compiler world HAMT pointers differ from bitmap" (TList [TBytes BS.empty,TList pointers])
  mutate "empty bucket" "invalid compiler world HAMT bucket width" (changeBucket [])
  mutate "large bucket" "invalid compiler world HAMT bucket width" (changeBucket (replicate 4 entry))
  mutate "duplicate bucket key" "duplicate or unsorted compiler world HAMT bucket keys" (changeBucket [entry,entry])
  mutate "entry arity" "invalid compiler world tuple" (changeBucket [TList [TBytes key]])
  mutate "key type" "expected string" (changeBucket [TList [TBytes (encode (TList [TInt 7])),value]])
  mutate "value type" "expected string" (changeBucket [TList [TBytes key,TInt 7]])
  let rootSlot encoded = fromIntegral (BS.head (SHA.hash encoded)) `div` 8 :: Int
      alternate = head [encode (TList [TString (T.pack ("changed-key-" ++ show n))])
        | n <- [0 :: Int ..], rootSlot (encode (TList [TString (T.pack ("changed-key-" ++ show n))])) /= rootSlot key]
  mutate "key route" "compiler world HAMT key has another hash route" (changeBucket [TList [TBytes alternate,value]])
  child <- case [BS.tail encoded | TTagged 42 (TBytes encoded) <- pointers
        , not (BS.null encoded),BS.head encoded == 0] of
    cid:_ | any ((== cid) . fst) blocks -> pure cid
    _ -> fail "HAMT fixture needs a genuine provided child"
  refused "missing HAMT child" "compiler world block child is absent" root (filter ((/= child) . fst) blocks)
  let emptyChildBody = encode (TList [TBytes BS.empty,TList []])
  emptyChild <- worldFixtureCID emptyChildBody
  let replaceLink (TTagged 42 (TBytes encoded)) | encoded == BS.cons 0 child = TTagged 42 (TBytes (BS.cons 0 emptyChild))
      replaceLink other = other
      changedRootBody = encode (node (map replaceLink pointers))
  changedRoot <- worldFixtureCID changedRootBody
  let childChanged = [(if key == child then emptyChild else key,if key == child then emptyChildBody else body)
        | (key,body) <- replace root changedRoot changedRootBody]
  refused "empty child" "compiler world HAMT pointers differ from bitmap" changedRoot childChanged

-- Mutations retain exactly their new root closure. Missing references remain
-- missing so the production verifier can observe them; obsolete valid blocks
-- cannot mask a schema refusal with a different extra-frontier failure.
worldFixtureReachableBlocks :: [BS.ByteString] -> [(BS.ByteString,BS.ByteString)] -> IO [(BS.ByteString,BS.ByteString)]
worldFixtureReachableBlocks roots pairs = do
  let available = Map.fromList pairs
      links (TTagged 42 (TBytes bytes)) | not (BS.null bytes),BS.head bytes == 0 = [BS.tail bytes]
      links (TList values) = concatMap links values
      links (TMap fields) = concatMap (\(key,value) -> links key ++ links value) fields
      links _ = []
      visit seen [] = pure seen
      visit seen (cid:rest) | Set.member cid seen = visit seen rest
      visit seen (cid:rest) = case Map.lookup cid available of
        Nothing -> visit (Set.insert cid seen) rest
        Just body -> case deserialiseFromBytes decodeTerm (BL.fromStrict body) of
          Right (remaining,value) | BL.null remaining -> visit (Set.insert cid seen) (links value ++ rest)
          _ -> fail "mutated fixture must remain one CBOR term before typed refusal"
  selected <- visit Set.empty roots
  pure (Map.toAscList (Map.restrictKeys available selected))

-- Mutation data only: positive content addresses always come from Materializer.
-- Deliberately malformed decoder DATA: remove one TYPE association from an
-- already admitted issuer parcel. Remaining binding facts and byte custody are
-- unchanged; the structural HAMT writer does not issue a compiler selection.
omitBashTypePrimary :: FilePath -> String -> BS.ByteString -> IO BS.ByteString
omitBashTypePrimary work omitted parcel = do
  (context,primary,rows,durable,pairs,lexicalRoot) <- decode parcel >>= \term -> case term of
    TList [context,TBytes primary,TList rows,durable,TList entries,lexicalRoot] -> do
      pairs <- forM entries $ \entry -> case entry of
        TList [TBytes cid,TBytes body] -> pure (cid,body)
        _ -> fail "Bash TYPE control needs genuine block pairs"
      pure (context,primary,rows,durable,pairs,lexicalRoot)
    _ -> fail "Bash TYPE control needs a genuine issuer parcel"
  original <- worldFixtureHamtRows pairs primary
  remaining <- fmap concat $ forM original $ \(owner,reference) -> do
    unit <- worldFixtureField "unit" owner
    name <- worldFixtureField "module" owner
    cid <- worldFixtureLink reference
    pure [TList [unit,name,TBytes cid] | (unit,name) /= (TString "main",TString (T.pack omitted))]
  unless (length remaining + 1 == length original) (fail "Bash TYPE control omitted another owner count")
  path <- issueCodecFixturePacket work "world-primary-maps.cbor" (encode
    (TList [TString "TPCODECFIXTURE1",TString "world-primary-maps",TList [TList [TList remaining]]]))
  (root,added) <- BS.readFile path >>= decode >>= \term -> case term of
    TList [TList [TBytes root,TList entries]] -> pure (root,entries)
    _ -> fail "Bash TYPE control needs one canonical malformed map"
  let retainedRows = [row | row@(TList [TList (TString unit:TString name:_),_]) <- rows
        , (unit,name) /= ("main",T.pack omitted)]
      blockEntries = [TList [TBytes cid,TBytes body] | (cid,body) <- pairs]
  unless (length retainedRows + 1 == length rows) (fail "Bash TYPE control removed another transport-row count")
  pure (encode (TList [context,TBytes root,TList retainedRows,durable,TList (added ++ blockEntries),lexicalRoot]))

worldFixtureCID :: BS.ByteString -> IO BS.ByteString
worldFixtureCID body = do
  digestBytes <- hexBytes (show (Crypto.hash body :: Crypto.Digest Crypto.Blake2b_256))
  pure (BS.pack [1,0x71,0xa0,0xe4,2,32] <> digestBytes)
  where
    hexBytes [] = pure BS.empty
    hexBytes (a:b:rest) = case readHex [a,b] of
      [(byte,"")] -> BS.cons byte <$> hexBytes rest
      _ -> fail "invalid test digest"
    hexBytes _ = fail "invalid test digest length"

ownedScopeInputReuse :: IO ()
ownedScopeInputReuse = withTiming $ withScratch $ \work ->
  bracket (newIORef []) (\owners -> readIORef owners >>= mapM_ hClose) $ \handles -> do
    forM_ ["CanonicalSource.hs","CanonicalDependency.hs"] $ \name ->
      copyFile ("test-source-boot/fixtures" </> name) (work </> name)
    original <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty CertifyHomeProductsCompile
      Nothing (work </> "CanonicalSource.hs") [work] Nothing
    fixture <- capturePreparedFixture work original
    (filePath,interfaceOnlyParcel) <- writeGenuineMetadataScopeWithContext ["CanonicalDependency"] [] work fixture
    fileOwner <- newExactInputOwner
    _ <- readExactScopeWithOwner fileOwner filePath >>= either fail pure
    (_,fileAgain) <- captureDiagnostics (readExactScopeWithOwner fileOwner filePath >>= either fail pure)
    unless (sum (counterValues "original_inputs.certificate.misses" fileAgain) == 1
        && counterValues "original_inputs.retained_encoded_bytes" fileAgain == [0])
      (fail "file-only fixture claimed owned continuation reuse")
    owner <- newExactInputOwner
    (fileScope,contextParcel) <- writeGenuineExecutionScopeWithContext
      ["CanonicalSource","CanonicalDependency"] ["CanonicalSource"] work fixture
    firstPath <- ownedFixtureScope handles fileScope
    semanticWorldInputControls Nothing (Just interfaceOnlyParcel) handles work firstPath contextParcel
    let publishedWork = work </> "published-world"
        publishedSources = publishedWork </> "sources"
    createDirectoryIfMissing True publishedSources
    forM_ ["PublishedConsumer.hs","PublishedSeed.hs","PublishedSibling.hs"] $ \name ->
      copyFile ("test-source-boot/fixtures" </> name) (publishedSources </> name)
    (publishedScope,publishedParcel) <- writeGenuinePublishedScopeWithContext
      (FixtureCompilerInput
        { fixtureWorkRoot = publishedWork
        , fixtureSourcePath = publishedSources </> "PublishedConsumer.hs"
        , fixtureIncludeRoots = [publishedSources] })
      "PublishedConsumer" "__prepared" ["PublishedSeed","PublishedSibling"]
    publishedOwned <- ownedFixtureScope handles publishedScope
    semanticWorldInputControls (Just ["PublishedSeed","PublishedSibling"]) Nothing handles publishedWork publishedOwned publishedParcel
    missingOwnedPartsRefuse firstPath
    capturedProofScope <- readExactScope firstPath >>= either fail pure
    missingCapturedProofPartsRefuse capturedProofScope
    (_,cold) <- captureDiagnostics (readExactScopeWithOwner owner firstPath >>= either fail pure)
    secondPath <- writeGenuineMetadataScope work ["CanonicalDependency"] fixture >>= ownedFixtureScope handles
    (_,contracted) <- captureDiagnostics (readExactScopeWithOwner owner secondPath >>= either fail pure)
    thirdPath <- writeGenuineExecutionScope ["CanonicalSource","CanonicalDependency"] ["CanonicalSource"] work fixture >>= ownedFixtureScope handles
    removeFile firstPath
    removeFile secondPath
    (third,warm) <- captureDiagnostics (readExactScopeWithOwner owner thirdPath >>= either fail pure)
    revalidateExactScope (prHscEnv (pprPipelineResult original)) third >>= either fail pure
    let total label = sum . counterValues label
    unless (total "original_inputs.certificate.misses" cold == 2
        && total "original_inputs.certificate.hits" contracted == 1
        && total "original_inputs.certificate.hits" warm == 2
        && total "original_inputs.certificate.misses" warm == 0
        && total "original_inputs.packages.hits" warm == 2
        && total "original_inputs.census.hits" warm == 2
        && total "original_inputs.graph.hits" warm > 0)
      (fail ("owned scope A/B/A failed to reuse its immutable facts: " ++ cold ++ contracted ++ warm))
    rotated <- newExactInputOwner
    (_,rehydrated) <- captureDiagnostics (readExactScopeWithOwner rotated thirdPath >>= either fail pure)
    unless (total "original_inputs.certificate.misses" rehydrated == 2)
      (fail "fresh physical owner inherited a prior worker's decoder")
    withFixtureEnvironment "TIDEPOOL_RETAINED_ORIGINAL_INPUT_BYTES" "0" $ do
      bounded <- newExactInputOwner
      live <- readExactScopeWithOwner bounded thirdPath >>= either fail pure
      let interfaces = [iface | (iface,_,_) <- scopeInterfaces live]
          decode = readScopedInterfaces (prHscEnv (pprPipelineResult original)) live interfaces >>= either fail pure
      unless (length interfaces == 2 && Set.size (Set.fromList (map exactSha256 interfaces)) == 2)
        (fail "zero-budget decoder control needs two genuine distinct interface owners")
      _ <- decode
      (_,decodedAgain) <- captureDiagnostics decode
      unless (sum [total ("exact_iface_read_calls." ++ exactModule iface) decodedAgain | iface <- interfaces]
              == toInteger (length interfaces)
          && sum [total ("exact_iface_decode_reuse." ++ exactModule iface) decodedAgain | iface <- interfaces] == 0)
        (fail "late live-scope decoding repopulated zero-budget inactive interface retention")
      (_,evicted) <- captureDiagnostics (readExactScopeWithOwner bounded thirdPath >>= either fail pure)
      unless (counterValues "original_inputs.retained_encoded_bytes" evicted == [0]
          && total "original_inputs.certificate.misses" evicted == 2)
        (fail "zero inactive allowance retained content or decoded facts")
    -- Permit either genuine image alone, but not both. The receiving scope owns
    -- both images even while the inactive pool evicts one of them.
    (_,imageCodec) <- readScopeCodecFixture thirdPath
    imageSizes <- case scopeCodecAcquisition imageCodec of
      Just (ContinueCodecOriginals _ (TList images)) -> forM images $ \image -> case image of
        TList [_,_,_,_,TList parts] -> do
          sizes <- forM parts $ \part -> case part of
            TList [_,_,TString sha,size,_,_] -> case size of
              TInt amount -> pure ((sha,toInteger amount),toInteger amount)
              TInteger amount -> pure ((sha,amount),amount)
              _ -> fail "owned image has another byte-count representation"
            _ -> fail "owned image has another part representation"
          pure (sum (Map.elems (Map.fromList sizes)))
        _ -> fail "owned image has another envelope"
      _ -> fail "genuine scope lacks continued original images"
    unless (length imageSizes == 2 && all (> 0) imageSizes)
      (fail "positive eviction fixture lacks two separately retainable images")

    -- Aggregate resource test: both original images are independently selected,
    -- World has a reservation, and a neutral row uses the exact residual.
    case scopeInterfaces capturedProofScope of
      [] -> fail "input retention test needs a real captured interface"
      (iface,_,_):_ -> do
        interface <- scopeInterfaceBytes capturedProofScope iface
        let unit = T.pack (exactUnit iface)
            name = T.pack (exactModule iface)
            (encoded,charge,createDonor) = retainModuleProductDonor unit name interface (CompleteModuleGroups [])
            limit = sum imageSizes + charge + 4096
        donor <- createDonor
        withFixtureEnvironment "TIDEPOOL_RETAINED_ORIGINAL_INPUT_BYTES" (show limit) $ do
          shared <- newExactInputOwner
          (_,images) <- captureDiagnostics (readExactScopeWithOwner shared thirdPath >>= either fail pure)
          let imageBytes = total "original_inputs.retained_encoded_bytes" images
              reserved = limit - imageBytes - charge
              publish = publishModuleRowDonor shared donor
          unless (reserved > 0 && imageBytes > 0) (fail "combined retention lacks disjoint positive owners")
          commitWorldInputRetention shared emptyWorldPayloads reserved (pure ())
          publish
          (_,combined) <- captureDiagnostics (readExactScopeWithOwner shared thirdPath >>= either fail pure)
          full <- moduleRowRetention shared
          unless (full == (1,charge,charge) && total "original_inputs.shared_optional_charged_bytes" combined == limit)
            (fail "shared image/World/row charge differs from its configured limit")
          commitWorldInputRetention shared emptyWorldPayloads (reserved+1) (pure ())
          afterWorld <- moduleRowRetention shared
          unless (afterWorld == (0,0,charge-1)) (fail "World growth failed to evict the optional row first")
          commitWorldInputRetention shared emptyWorldPayloads limit (pure ())
          commitWorldInputRetention shared emptyWorldPayloads (reserved+1) (pure ())
          publish
          (count,_,_) <- moduleRowRetention shared
          unless (count == 1) (fail "released image retention did not admit the row")
          (_,reopened) <- captureDiagnostics (readExactScopeWithOwner shared thirdPath >>= either fail pure)
          afterImages <- moduleRowRetention shared
          unless (afterImages == (0,0,charge-1) && total "original_inputs.retained_encoded_bytes" reopened == imageBytes
              && moduleProductDigest encoded == SHA.hash (moduleProductBytes encoded))
            (fail "reopened images failed to displace the row while keeping the live output")

    let positiveLimit = maximum imageSizes
    unless (positiveLimit < sum imageSizes)
      (fail "positive eviction fixture lacks two separately retainable images")
    withFixtureEnvironment "TIDEPOOL_RETAINED_ORIGINAL_INPUT_BYTES" (show positiveLimit) $ do
      -- World bytes reserve against the same optional pool. World graph/node
      -- counts cannot consume original-image slots; a zero-byte reservation
      -- leaves the existing image retention policy unchanged.
      shared <- newExactInputOwner
      sharedLive <- readExactScopeWithOwner shared thirdPath >>= either fail pure
      commitWorldInputRetention shared emptyWorldPayloads 0 (pure ())
      (_,unreserved) <- captureDiagnostics (readExactScopeWithOwner shared thirdPath >>= either fail pure)
      unless (total "original_inputs.retained_encoded_bytes" unreserved > 0
          && total "original_inputs.certificate.hits" unreserved > 0)
        (fail "zero World byte reservation consumed original-image retention")
      let byteLimit = optionalInputByteLimit (exactInputRetentionLimits shared)
          interfaces = [iface | (iface,_,_) <- scopeInterfaces sharedLive]
          decode = readScopedInterfaces (prHscEnv (pprPipelineResult original)) sharedLive interfaces >>= either fail pure
      before <- mapM (scopeInterfaceBytes sharedLive) interfaces
      _ <- decode
      published <- newIORef False
      commitWorldInputRetention shared emptyWorldPayloads byteLimit (writeIORef published True)
      installed <- readIORef published
      unless installed (fail "shared retention did not publish its world reservation")
      _ <- decode
      (_,decoded) <- captureDiagnostics decode
      unless (sum [total ("exact_iface_read_calls." ++ exactModule iface) decoded | iface <- interfaces] == 2
          && sum [total ("exact_iface_decode_reuse." ++ exactModule iface) decoded | iface <- interfaces] == 0)
        (fail "world reservation left optional image decoding in another pool")
      (_,reserved) <- captureDiagnostics (readExactScopeWithOwner shared thirdPath >>= either fail pure)
      unless (counterValues "original_inputs.retained_encoded_bytes" reserved == [0]
          && total "original_inputs.certificate.misses" reserved == 2)
        (fail "legacy acquisition ignored the shared world reservation")
      after <- mapM (scopeInterfaceBytes sharedLive) interfaces
      unless (before == after) (fail "world reservation revoked live raw input custody")
      commitWorldInputRetention shared emptyWorldPayloads 0 (pure ())
      _ <- readExactScopeWithOwner shared thirdPath >>= either fail pure
      (_,released) <- captureDiagnostics (readExactScopeWithOwner shared thirdPath >>= either fail pure)
      unless (total "original_inputs.retained_encoded_bytes" released > 0
          && total "original_inputs.certificate.hits" released > 0)
        (fail "released world reservation failed to restore the same optional pool")
      bounded <- newExactInputOwner
      (live,evicted) <- captureDiagnostics (readExactScopeWithOwner bounded thirdPath >>= either fail pure)
      let interfaces = [iface | (iface,_,_) <- scopeInterfaces live]
          decode = readScopedInterfaces (prHscEnv (pprPipelineResult original)) live interfaces >>= either fail pure
      unless (length interfaces == 2 && Set.size (Set.fromList (map exactSha256 interfaces)) == 2)
        (fail "positive-budget decoder control needs two genuine distinct interface owners")
      _ <- decode
      (_,decodedAgain) <- captureDiagnostics decode
      unless (sum [total ("exact_iface_decode_reuse." ++ exactModule iface) decodedAgain | iface <- interfaces] > 0
          && sum [total ("exact_iface_read_calls." ++ exactModule iface) decodedAgain | iface <- interfaces] > 0)
        (fail "positive inactive allowance did not separate retained and live-only interface decoding")
      unless (total "original_inputs.retained_encoded_bytes" evicted > 0
          && total "original_inputs.evicted_encoded_bytes" evicted > 0)
        (fail "positive allowance did not retain and evict genuine images")
      putStrLn ("owned input positive allowance=" ++ show positiveLimit
        ++ " retained=" ++ show (total "original_inputs.retained_encoded_bytes" evicted)
        ++ " evicted=" ++ show (total "original_inputs.evicted_encoded_bytes" evicted))
      receiving <- writeGenuineMetadataScope work ["CanonicalDependency"] fixture >>= ownedFixtureScope handles
      _ <- readExactScopeWithOwner bounded receiving >>= either fail pure
      -- Change only image order: the same issued complete scope now retains
      -- Source first. Restoring the same full images Dependency first must
      -- evict Source's optional decode while the old complete scope stays usable.
      (_,codec) <- readScopeCodecFixture thirdPath
      (arenas,images) <- case scopeCodecAcquisition codec of
        Just (ContinueCodecOriginals arenas (TList images)) -> pure (arenas,images)
        _ -> fail "publication control needs genuine owned images"
      let sourceFirst image = case image of
            TList [_,_,TString name,_,_] -> name /= "CanonicalSource"
            _ -> True
          failedPath = work </> "failed-scope-publication.cbor"
      BS.writeFile failedPath (toStrictByteString (encodeTerm (scopeCodecTerm
        (replaceScopeCodecAcquisition (ContinueCodecOriginals arenas
          (TList (sortOn sourceFirst images))) codec))))
      forM_ [False,True] $ \asynchronous -> do
        let kind = if asynchronous then "async" else "io"
        atomicOwner <- newExactInputOwner
        oldLive <- readExactScopeWithOwner atomicOwner failedPath >>= either fail pure
        _ <- readExactScopeWithOwner atomicOwner thirdPath >>= either fail pure
        let oldInterfaces = [iface | (iface,_,_) <- scopeInterfaces oldLive]
            decodeOld = readScopedInterfaces (prHscEnv (pprPipelineResult original)) oldLive oldInterfaces >>= either fail pure
        _ <- decodeOld
        (_,beforeFailed) <- captureDiagnostics decodeOld
        unless (total "exact_iface_read_calls.CanonicalSource" beforeFailed == 1
            && total "exact_iface_decode_reuse.CanonicalSource" beforeFailed == 0
            && total "exact_iface_decode_reuse.CanonicalDependency" beforeFailed == 1)
          (fail "publication control did not establish Dependency-only inactive decoder retention")
        attempted <- failRetainedCountWrite asynchronous (readExactScopeWithOwner atomicOwner failedPath)
        unless (case (kind,attempted) of
            ("io",Right (Left reason)) -> "injected retained-count write failure" `isInfixOf` reason
            ("async",Left problem) -> fromException problem == Just ThreadKilled
            _ -> False)
          (fail ("scope publication did not reach its injected " ++ kind ++ " failure"))
        (_,afterFailed) <- captureDiagnostics (decodeOld >> decodeOld)
        unless (total "exact_iface_read_calls.CanonicalSource" afterFailed == 2
            && total "exact_iface_decode_reuse.CanonicalSource" afterFailed == 0
            && total "exact_iface_decode_reuse.CanonicalDependency" afterFailed == 2)
          (fail ("failed " ++ kind ++ " acquisition split raw custody from decoder retention: " ++ afterFailed))
        -- Probe only Dependency after the decoder observations: aggregate
        -- full-scope hit counts cannot distinguish retained Dependency/Source.
        (_,stillPrevious) <- captureDiagnostics (readExactScopeWithOwner atomicOwner receiving >>= either fail pure)
        unless (total "original_inputs.certificate.hits" stillPrevious == 1
            && total "original_inputs.certificate.misses" stillPrevious == 0)
          (fail "failed acquisition discarded previous raw input facts")
      forM_ (scopeInterfaces live) $ \(iface,_,_) -> do
        bytes <- scopeInterfaceBytes live iface
        bracket (BS.readFile (exactPath iface)) (BS.writeFile (exactPath iface)) $ \_ -> do
          BS.writeFile (exactPath iface) (BS.singleton 0)
          held <- scopeInterfaceBytes live iface
          unless (held == bytes) (fail "inactive eviction dropped live original custody")
          revalidateExactScope (prHscEnv (pprPipelineResult original)) live >>= \result ->
            either fail pure result
      revalidateExactScope (prHscEnv (pprPipelineResult original)) live >>= either fail pure
    -- GHC opens FIFO descriptors nonblocking, so an already-open RDWR peer
    -- prevents an early EOF. The reader's blocked state then establishes that
    -- admission has started its incomplete-manifest read before cancellation.
    python <- lookupEnv "TIDEPOOL_TEST_PYTHON" >>= maybe (fail "missing declared fixture Python") pure
    fifo <- makeAbsolute (work </> "pending-exact-scope.cbor")
    callProcess python ["-c","import os,sys; os.mkfifo(sys.argv[1])",fifo]
    let script = "import os,sys; fd=os.open(sys.argv[1],os.O_RDWR); os.write(fd,b'\\x00'); print('ready',flush=True); sys.stdin.readline(); os.close(fd)"
        peer = (proc python ["-c",script,fifo]) {std_in=CreatePipe,std_out=CreatePipe}
    withCreateProcess peer $ \input output _ processHandle -> case (input,output) of
      (Just commands,Just responses) -> do
        ready <- timeout 5000000 (hGetLine responses)
        unless (ready == Just "ready") (fail "input cancellation peer did not open its FIFO")
        readerDone <- newEmptyMVar
        bracket (forkIO ((try (readExactScopeWithOwner owner fifo) :: IO (Either SomeException (Either String ExactScope)))
            >>= putMVar readerDone)) killThread $ \reader -> do
          let await = do
                status <- threadStatus reader
                case status of
                  ThreadBlocked reason -> pure reason
                  ThreadRunning -> threadDelay 1000 >> await
                  _ -> fail ("exact input admission did not block on its partial manifest: " ++ show status)
          blocked <- timeout 5000000 await
          case blocked of
            Just reason -> putStrLn ("owned input cancelled admission blocked=" ++ show reason)
            Nothing -> fail "exact input admission did not reach its pending read"
          killThread reader
          settled <- timeout 5000000 (takeMVar readerDone)
          unless (case settled of
            Just (Left problem) -> fromException problem == Just ThreadKilled
            _ -> False) (fail "exact input admission swallowed cancellation or failed to settle")
        hPutStrLn commands "release"
        hFlush commands
        completed <- timeout 5000000 (waitForProcess processHandle)
        unless (completed == Just ExitSuccess) (fail "cancelled input admission retained its fixture peer")
      _ -> fail "input cancellation peer lacks its declared pipes"
    (_,afterCancellation) <- captureDiagnostics (readExactScopeWithOwner owner thirdPath >>= either fail pure)
    unless (total "original_inputs.certificate.hits" afterCancellation == 2)
      (fail "cancelled admission discarded the previous complete owner state")
    replacement <- newExactInputOwner
    (_,afterReplacement) <- captureDiagnostics (readExactScopeWithOwner replacement thirdPath >>= either fail pure)
    unless (total "original_inputs.certificate.misses" afterReplacement == 2)
      (fail "replacement owner inherited cancelled physical-worker facts")
    putStrLn ("owned exact inputs: A/B/A reuse, deleted manifests, rotation, positive/live and zero-budget eviction, cancelled admission and replacement passed\n" ++ warm)

-- Fail a real timing write at the old decoder/raw publication split. A one-shot
-- encoder delegates UTF-8 unchanged and recognizes only consumed characters;
-- chunk boundaries and retries cannot silently miss or duplicate the injection.
failRetainedCountWrite :: Bool -> IO a -> IO (Either SomeException a)
failRetainedCountWrite asynchronous action = do
  fired <- newIORef False
  (result,_) <- captureDiagnostics $
    if asynchronous then do
      reached <- newEmptyMVar
      blocked <- newEmptyMVar
      done <- newEmptyMVar
      let retire reader = do
            settled <- timeout 5000000 (killThread reader >> readMVar done)
            case settled of
              Nothing -> fail "publication fault observer did not join its acquisition thread"
              Just _ -> pure ()
      bracket (forkIO (try (withRetainedCountFault fired
          (putMVar reached () >> takeMVar blocked) action) >>= putMVar done)) retire $ \reader -> do
        observed <- timeout 5000000 (takeMVar reached)
        unless (observed == Just ()) (fail "publication cancellation did not reach its timing write")
        killThread reader
        timeout 5000000 (readMVar done) >>= maybe
          (fail "publication cancellation did not settle") pure
    else try (withRetainedCountFault fired
      (throwIO (userError "injected retained-count write failure")) action)
  didFire <- readIORef fired
  unless didFire (fail "publication failure control did not reach its timing write")
  pure result

withRetainedCountFault :: IORef Bool -> IO () -> IO a -> IO a
withRetainedCountFault = withDiagnosticCountFault "original_inputs.retained_encoded_bytes"

withDiagnosticCountFault :: String -> IORef Bool -> IO () -> IO a -> IO a
withDiagnosticCountFault counter = withDiagnosticWriteFault ("tidepool-count name=" ++ counter ++ " ")

-- A Make worker marker cancels the request whose bracket owns worker
-- settlement. Killing only the marker thread can strand Make's result wait.
-- The callback must neither join nor wait for that cancelled request.
cancelCompilerRequestFromWorker :: ThreadId -> IO ()
cancelCompilerRequestFromWorker requestOwner = do
  worker <- myThreadId
  when (worker == requestOwner)
    (fail "compiler worker cancellation marker ran on the request owner")
  throwTo requestOwner ThreadKilled

withDiagnosticWriteFault :: String -> IORef Bool -> IO () -> IO a -> IO a
withDiagnosticWriteFault marker fired fault action = do
  previous <- captureDiagnosticScope
  let intercept line = do
        when (marker `isInfixOf` line) $ do
          first <- atomicModifyIORef' fired (\seen -> (True,not seen))
          when first fault
        diagnosticSink previous line
  withCompilerDiagnostics intercept action

-- One genuine preparation exercises the admitted-operation boundary. The
-- held recipe is parsed once per plan or receiving admission; private helper
-- allocation is deterministic without consulting imported compiler Names.
-- Rooted boot supplies the production package profile through its actual
-- service association rather than an observation-only fixture scope.
withCapturedWorldContext
  :: (IORef [Handle] -> FilePath -> BS.ByteString -> BS.ByteString -> BS.ByteString -> FilePath -> IO result)
  -> IO result
withCapturedWorldContext use = withTiming $ withScratch $ \work ->
  bracket (newIORef []) (\owners -> readIORef owners >>= mapM_ hClose) $ \handles -> do
    forM_ ["CanonicalSource.hs","CanonicalDependency.hs"] $ \name ->
      copyFile ("test-source-boot/fixtures" </> name) (work </> name)
    original <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty CertifyHomeProductsCompile
      Nothing (work </> "CanonicalSource.hs") [work] Nothing
    fixture <- capturePreparedFixture work original
    (scopePath,contextParcel) <- writeGenuineExecutionScopeWithContext
      ["CanonicalSource","CanonicalDependency"] ["CanonicalSource"] work fixture
    scope <- readExactScope scopePath >>= either fail pure
    let producerHex = scopeProducerSha256 scope
    producer <- rawWorldHex producerHex
    profile <- rootedProfileIdentity >>= rawWorldHex
    use handles work producer profile contextParcel scopePath

-- Real native input supplies the interface and nominal Original association.
-- The lower compiler probe intentionally stops before certification; it tests
-- TYPE/Name preservation, never executable readiness or exchange permissions.
worldCarriedImportTypes :: IO ()
worldCarriedImportTypes = worldCarriedImportFixture CarriedTypeCase

worldCarriedLiteralBash :: IO ()
worldCarriedLiteralBash = worldCarriedImportFixture CarriedBashCase

worldBashMixedInputs :: IO ()
worldBashMixedInputs = worldCarriedImportFixture MixedBashInputsCase

data CarriedImportFixtureCase = CarriedTypeCase | CarriedBashCase | MixedBashInputsCase
  deriving (Eq)

worldImportProvenanceLaws :: IO ()
worldImportProvenanceLaws = do
  let parent = ("main","P")
      child = ("main","C")
      other = ("main","Q")
      physicalOnly = Map.fromList
        [(parent,WorldImportPhysical [child]),(child,WorldImportSourceless [])]
      typeOwners = Set.fromList [parent,child]
      physicalScopes = Map.singleton parent GraphDemandedSourceCandidate
      physicalRoots = [(PhysicalParentClosureCandidate,parent)]
  scopes <- either fail pure (classifyWorldImportScopes physicalRoots physicalOnly)
  unless (Map.lookup child scopes == Just PhysicalParentClosureCandidate)
    (fail "physical parent's source-less child acquired independent lexical scope")
  case reachWorldImports (Just (Set.singleton child)) typeOwners physicalOnly scopes physicalScopes of
    Left reason | "unauthorized source-less home import" `isInfixOf` reason -> pure ()
    _ -> fail "unrooted F -> C source-less import acquired physical parent authority"
  reached <- either fail pure (reachWorldImports (Just typeOwners) typeOwners
    physicalOnly scopes physicalScopes)
  unless (coversTypeOwners reached && reachedOwners reached == Set.fromList [parent,child])
    (fail "F -> P -> C plus F -> C lost admitted physical-parent closure")
  -- Reuse is sound for graph extensions exactly when no additional
  -- TYPE owner can become reachable or newly require rejection.
  let direct = Map.singleton parent DirectHeaderSourceRoot
      project types = reachWorldImports Nothing types physicalOnly scopes direct
      extended types roots = reachWorldImports (Just roots) types physicalOnly scopes direct
      extra = Set.insert other typeOwners
  complete <- either fail pure (project typeOwners)
  unless (coversTypeOwners complete && reachedOwners complete == typeOwners)
    (fail "a closed physical parent and child lost their import proof")
  forM_ (Set.toList (Set.powerSet extra)) $ \roots -> do
    after <- either fail pure (extended typeOwners roots)
    unless (coversTypeOwners after && reachedOwners after == reachedOwners complete)
      (fail "extending the source graph changed a closed import selection")
  partial <- either fail pure (project extra)
  when (coversTypeOwners partial) (fail "TYPE-only custody was treated as lexical selection")
  case extended extra (Set.singleton other) of
    Left reason | "unauthorized source-less home import" `isInfixOf` reason -> pure ()
    _ -> fail "partial selection hid the discovery of a TYPE-only owner"
  let shared = Map.insert other (WorldImportSourceless [child]) physicalOnly
      reasons = [(PhysicalParentClosureCandidate,parent),(RecipeOrLexicalClosureCandidate,other)]
  first <- either fail pure (classifyWorldImportScopes reasons shared)
  reversed <- either fail pure (classifyWorldImportScopes (reverse reasons) shared)
  unless (first == reversed && Map.lookup child first == Just RecipeOrLexicalClosureCandidate)
    (fail "World source provenance depends on root traversal order")

-- This model uses the fixture's real certificate identities and canonical
-- adjacency. Its unit source payload never enters production admission.
worldImportCandidateMergeLaws :: ExactScope -> IO (Map.Map (String,String) (ExactIfaceArtifact,CanonicalInterfaceProof,[(String,String)]))
worldImportCandidateMergeLaws scope = do
  let parent = ("main","Tidepool.Effects.Core")
      child = ("main","Tidepool.Duration")
      visit known [] = pure known
      visit known (key:pending)
        | Map.member key known = visit known pending
        | otherwise = do
            proof <- maybe (fail ("merge law lacks genuine proof: " ++ show key)) pure
              (Map.lookup key (scopeModuleInterfaceProofs scope))
            imports <- maybe (fail "merge law requires a genuine SourceOriginal") pure (canonicalSourceImports proof)
            unless (all (\(_,_,boot,_) -> not boot) imports) (fail "merge law unexpectedly reached a boot edge")
            let (artifact,_,_) = canonicalInterfaceInput proof
                edges = Set.toAscList (Set.fromList [(unit,name) | (_,name,_,Just unit) <- imports])
            visit (Map.insert key (artifact,proof,edges) known) (edges ++ pending)
  rows <- visit Map.empty [parent]
  unless (Map.member child rows) (fail "merge law lost the real physical-parent child edge")
  let source key reason = case Map.lookup key rows of
        Just (artifact,proof,edges) -> AdmittedSourcelessOriginal reason artifact proof edges
        Nothing -> error "genuine merge model lost its closed owner"
      physical reason = case Map.lookup parent rows of
        Just (artifact,proof,edges) -> PhysicalWorldImportCandidate reason artifact proof () edges
        Nothing -> error "genuine merge model lost its parent"
      base = Map.insert parent (physical GraphDemandedSourceCandidate)
        (Map.mapWithKey (\key _ -> source key PhysicalParentClosureCandidate) rows)
      sourceScopes = Map.fromList [(key,PhysicalParentClosureCandidate) | key <- Map.keys rows,key /= parent]
      physicalScopes = Map.singleton parent GraphDemandedSourceCandidate
      graph candidate = case candidate of
        AdmittedSourcelessOriginal _ _ _ edges -> WorldImportSourceless edges
        PhysicalWorldImportCandidate _ _ _ _ edges -> WorldImportPhysical edges
        AdmittedDeclarationFacade _ -> WorldImportFacade
      scopes candidates = (Map.mapMaybe (\candidate -> case candidate of
          AdmittedSourcelessOriginal reason _ _ _ -> Just reason; _ -> Nothing) candidates,
        Map.mapMaybe (\candidate -> case candidate of
          PhysicalWorldImportCandidate reason _ _ _ _ -> Just reason; _ -> Nothing) candidates)
      closure roots = close Set.empty roots
        where
          close seen [] = seen
          close seen (key:pending)
            | key `Set.member` seen = close seen pending
            | otherwise = case Map.lookup key rows of
                Just (_,_,edges) -> close (Set.insert key seen) (edges ++ pending)
                Nothing -> error "genuine merge closure is incomplete"
      requireOutcome candidates expectedScopes roots expectedReached = do
        unless (scopes candidates == expectedScopes) (fail "merge changed the complete source/physical authority rosters")
        reached <- either fail pure (reachWorldImports (Just roots) (Map.keysSet rows)
          (Map.map graph candidates) (fst (scopes candidates)) (snd (scopes candidates)))
        unless (reachedOwners reached == expectedReached && coversTypeOwners reached == (expectedReached == Map.keysSet rows)) (fail "merge changed the complete reached authority closure")
      cases = [(Map.singleton child (source child RecipeOrLexicalClosureCandidate)
                ,(Map.insert child RecipeOrLexicalClosureCandidate sourceScopes,physicalScopes)
                ,Set.singleton child,closure [child])
              ,(Map.singleton child (source child DirectLexicalImportRoot)
                ,(Map.insert child DirectLexicalImportRoot sourceScopes,physicalScopes)
                ,Set.empty,closure [child])
              ,(Map.singleton parent (physical DirectHeaderSourceRoot)
                ,(sourceScopes,Map.singleton parent DirectHeaderSourceRoot)
                ,Set.singleton child,closure [parent])]
  forM_ cases $ \(added,expected,roots,reached) ->
    forM_ [(base,added),(added,base)] $ \(left,right) -> do
      merged <- either fail pure (mergeWorldImportCandidates left right)
      requireOutcome merged expected roots reached
  let parentSourceless = Map.singleton parent (source parent RecipeOrLexicalClosureCandidate)
  keptPhysical <- either fail pure (mergeWorldImportCandidates base parentSourceless)
  requireOutcome keptPhysical (sourceScopes,physicalScopes) (Set.singleton parent) (closure [parent])
  keptSourceless <- either fail pure (mergeWorldImportCandidates parentSourceless base)
  requireOutcome keptSourceless (Map.insert parent RecipeOrLexicalClosureCandidate sourceScopes,Map.empty)
    (Set.singleton parent) (closure [parent])
  putStrLn "World merge laws: both orders preserve complete scope rosters and reached authority"
  pure rows

data BashInputOutcome = BashInputAccepted | BashInputUnsupported
  | BashInputNativeRefused String | BashInputTypeRefused String | BashInputSourceRefused String
  | BashInputUnrootedRefused
  deriving (Eq)

data BashRecipeReceiptExpectation
  = SelectedPhysicalRecipeReceipt
  | FreshRecipePhysicalTextReceipt
  | FreshRecipeSourcelessTextReceipt

-- Exercise the source held by a real World result. A warm immutable leaf
-- cannot endorse either a contradictory witness or a different Finder path.
-- The alternate path itself must remain mutable between validations.
checkRootedPackageSelection :: FilePath -> PackageRootSource -> HscEnv -> IO ()
checkRootedPackageSelection alternate source environment = do
  owner <- findImportedModule environment (mkModuleName "Data.Complex") NoPkgQual >>= \found ->
    case found of
      Found _ selected -> pure selected
      _ -> fail "rooted package control could not select Data.Complex"
  expected <- packageImportRoot environment owner >>= either fail pure
  -- This module is outside the fixture's imports. Its first rooted observation
  -- must come from physically capturing the selected sidecar interface.
  let unit = T.pack (packageUnit expected)
      path = packagePath expected
      seal = T.pack (packageSha256 expected)
      capture offers wanted = captureSelectedPackageWitnesses source offers
        (alternate ++ "-capture") Map.empty [(unit,T.pack (packageModule expected),path,wanted)]
      readBytes = "certified_package_capture_read_bytes"
      reusedBytes = "certified_package_capture_reused_bytes"
  bytes <- BS.readFile path
  let size = BS.length bytes
      offer = Set.singleton (SHA.hash bytes,fromIntegral size)
  capture offer (T.replicate 64 "0") >>= \case
    Left _ -> pure ()
    Right _ -> fail "capture accepted a contradictory package seal"
  unprimed <- offeredPackageInterface source offer unit path seal
  unless (isNothing unprimed) (fail "refused capture produced a rooted observation")
  (_,counts,_) <- captureDiagnosticsWithCounters [(readBytes,2),(reusedBytes,2)] $ do
    _ <- capture Set.empty seal >>= either fail pure
    capture offer seal >>= either fail pure
  unless (capturedDiagnosticCounterValues counts readBytes == Just [fromIntegral size,0]
      && capturedDiagnosticCounterValues counts reusedBytes == Just [0,fromIntegral size])
    (fail "verified sidecar capture did not supply the next exact package offer")
  forM_ [(unit,alternate),("other-unit",path)] $ \(other,file) -> do
    misplaced <- offeredPackageInterface source offer other file seal
    unless (isNothing misplaced) (fail "package offer escaped its observed route")
  let validate = validatePackageImportRootUsing source
      refuse env witness = validate env witness >>= \checked -> case checked of
        Left _ -> pure ()
        Right () -> fail "rooted package control accepted stale evidence"
  validate environment expected >>= either fail pure
  refuse environment expected {packageSha256=replicate 64 '0'}
  (_,location) <- readPackageInterface environment owner >>= either (fail . show) pure
  BS.readFile (packagePath expected) >>= BS.writeFile alternate
  finder <- initFinderCache
  addModuleToFinder finder (GWIB owner NotBoot) (location {ml_hi_file=alternate})
  let isolated = environment {hsc_FC=finder}
      moved = expected {packagePath=alternate}
  refuse isolated expected
  validate isolated moved >>= either fail pure
  BS.writeFile alternate "changed"
  refuse isolated moved

worldCarriedImportFixture :: CarriedImportFixtureCase -> IO ()
worldCarriedImportFixture fixtureCase = withTiming $ withScratch $ \work ->
  bracket (newIORef []) (\owners -> readIORef owners >>= mapM_ hClose) $ \handles -> do
    let literalBash = fixtureCase /= CarriedTypeCase
        rootA = work </> "producer"
        rootB = work </> "consumer"
        definingNames = ["CanonicalPartial", "CanonicalPartialConsumer"]
        facadeNames = ["CanonicalPartialFacade", "CanonicalPartialFacadeAgain"]
        bashSources = ["Tidepool/QQ/Bash.hs","Tidepool/Command/Types.hs","Tidepool/Data/Text.hs"]
        names = definingNames ++ facadeNames
        carriedLine = "import qualified CanonicalPartialFacadeAgain"
        observation = unlines
          ["{-# LANGUAGE DataKinds, KindSignatures #-}","module WorldObservation where"
          ,"import Prelude","import qualified Data.Proxy","import Data.Kind (Type)"
          ,"import Control.Monad.Freer (Eff)"
          ,"__tidepool_inspection_row :: Data.Proxy.Proxy ('[] :: [Type -> Type])"
          ,"__tidepool_inspection_row = Data.Proxy.Proxy"]
        template = unlines
          [if literalBash then "{-# LANGUAGE DataKinds, FlexibleContexts, QuasiQuotes #-}"
            else "{-# LANGUAGE DataKinds, FlexibleContexts #-}","{{CELL_PRAGMAS}}","module CellCheck where"
          ,"import Prelude","import Control.Monad.Freer (Eff)","{{CELL_IMPORTS}}"
          ,"__tidepoolInEffectRow :: Eff '[] value -> Eff '[] value"
          ,"__tidepoolInEffectRow = id","{{CELL_DECLS}}"
          ,"__tidepool_cell_check :: Eff '[] ()"
          ,"__tidepool_cell_check = do { {{CELL_BODY}} ; pure () }"]
        lexical = lexicalWithSurface TNull
        lexicalWithSurface = lexicalWithObservation observation TNull
        lexicalWithObservation fragment native surface lines' parcel = case deserialiseFromBytes decodeTerm (BL.fromStrict parcel) of
          Right (remaining,TList [context,primary,rows,durable,TList blocks,_]) | BL.null remaining -> do
            let body = encode (TList [TString "TPCWLEX2",TList (map (TString . T.pack) lines'),surface
                  ,TList [TInt 0,TString (T.pack fragment),TList [],native]])
            cid <- worldFixtureCID body
            pure (encode (TList [context,primary,rows,durable
              ,TList (TList [TBytes cid,TBytes body]:blocks),TBytes cid]))
          _ -> fail "carried-import fixture lost the actual producer parcel"
    mapM_ (createDirectoryIfMissing True) [rootA,rootB]
    forM_ definingNames $ \name -> copyFile ("test-source-boot/fixtures" </> name ++ ".hs") (rootA </> name ++ ".hs")
    writeFile (rootA </> "CanonicalPartialFacade.hs") $ if literalBash then unlines
      ["module CanonicalPartialFacade (module CanonicalPartialConsumer, bash) where"
      ,"import CanonicalPartialConsumer", "import Tidepool.QQ.Bash (bash)"]
      else unlines ["module CanonicalPartialFacade (module CanonicalPartialConsumer) where"
        ,"import CanonicalPartialConsumer"]
    writeFile (rootA </> "CanonicalPartialFacadeAgain.hs") $ unlines
      ["module CanonicalPartialFacadeAgain (module CanonicalPartialFacade) where"
      ,"import CanonicalPartialFacade"]
    libraryRoot <- lookupEnv "TIDEPOOL_PRELUDE_DIR" >>= maybe
      (fail "missing declared literal Bash library source") pure
    effectsRoot <- lookupEnv "TIDEPOOL_TEST_EFFECTS_DIR" >>= maybe
      (fail "missing declared effect source") pure
    (scopePath,parcel,originalCapture) <- if literalBash then do
      let target = rootA </> "PublishedBashConsumer.hs"
          publicationWork = work </> "published-bash"
      createDirectory publicationWork
      writeFile target $ unlines
        ["module PublishedBashConsumer (__prepared) where"
        ,"import qualified CanonicalPartialFacadeAgain"
        ,"__prepared :: Int"
        ,"__prepared = CanonicalPartialFacadeAgain.usePartial 1"]
      requireUserError "published Bash work/source overlap"
        "published fixture work must be outside its captured include roots" $
        writeGenuinePublishedScopeWithContext
          (FixtureCompilerInput {fixtureWorkRoot=rootA,fixtureSourcePath=target
            ,fixtureIncludeRoots=[rootA,libraryRoot,effectsRoot]})
          "PublishedBashConsumer" "__prepared" ["CanonicalPartialFacadeAgain"]
      (scope,context) <- writeGenuinePublishedScopeWithContext
        (FixtureCompilerInput {fixtureWorkRoot=publicationWork,fixtureSourcePath=target
          ,fixtureIncludeRoots=[rootA,libraryRoot,effectsRoot]})
        "PublishedBashConsumer" "__prepared" ["CanonicalPartialFacadeAgain"]
      pure (scope,context,Nothing)
    else do
      original <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty CertifyHomeProductsCompile
        Nothing (rootA </> "CanonicalPartialFacadeAgain.hs") [rootA] Nothing
      fixture <- capturePreparedFixture rootA original
      (scope,context) <- writeGenuineExecutionScopeWithContext names names rootA fixture
      pure (scope,context,Just (prHscEnv (pprPipelineResult original),fixture))
    scope <- readExactScope scopePath >>= either fail pure
    producer <- rawWorldHex (scopeProducerSha256 scope)
    profile <- rootedProfileIdentity >>= rawWorldHex
    carried <- lexical [carriedLine] parcel
    (packetPath,_) <- if literalBash
      then do
        libraryFiles <- captureWorldSourceFiles libraryRoot libraryRoot
        writeWorldCellAdmissionPacketOmittingSources handles rootB producer profile carried []
          (map (BS8.unpack . fst) libraryFiles)
      else writeWorldCellAdmissionPacket handles rootB producer profile carried
    owner <- newExactInputOwner
    facts <- readWorldInputsWithOwner owner packetPath
    -- These are distinct admitted Originals that expose one defining Name.
    -- Reexport membership must not compete with its defining association.
    let selectedReferences = [worldOriginalReferenceFor facts
          (mkModule (stringToUnit "main") (mkModuleName name))
          | name <- "CanonicalPartialConsumer" : facadeNames]
    unless (all (/= Nothing) selectedReferences && Set.size (Set.fromList selectedReferences) == 3)
      (fail "reexport fixture omitted distinct defining/facade Original associations")
    forM_ originalCapture $ \(environment,_) -> sourceBasisConcurrency facts environment
    when literalBash $ forM_ ["Tidepool.QQ.Bash","Tidepool.Command.Types","Tidepool.Data.Text"] $ \name ->
      unless (isJust (worldOriginalReferenceFor facts (mkModule (stringToUnit "main") (mkModuleName name))))
        (fail ("genuine Published Bash route omitted its selected Original: " ++ name))
    unless (all (\root -> all (\name -> not (Map.member (name ++ ".hs") (worldSourceFiles root))) names)
        (worldSourceRoots (worldInputsSources facts)))
      (fail "source-less World import fixture accidentally captured producer sources")
    when literalBash $ unless (all (\root -> all (\path -> not (Map.member path (worldSourceFiles root))) bashSources)
        (worldSourceRoots (worldInputsSources facts)))
      (fail "literal Bash retained-source control accidentally captured audited provider source")
    operandSelection <- if literalBash then pure Nothing else do
      environment <- maybe (fail "ordinary operand control lacks its compiler capture") (pure . fst) originalCapture
      operandPacket <- newPacketDirectory work "carried-operand-fixture"
      BS.writeFile (operandPacket </> "request.cbor")
        (encode (TList [TString "TPSOURCEBOOTHISTORICALVALUETYPE1"]))
      operandCompletion <- runPacketProducer WorldValueTypeProducer operandPacket
      operandBytes <- completedPacketOutput operandCompletion (operandPacket </> "world-value-types.cbor")
      operandTerms <- worldFixtureTerm operandBytes >>= \term -> case term of
        TList [TString "TPCWHISTORICALTYPEFIXTURE1",_,first,second] -> pure [first,second]
        _ -> fail "carried operand fixture omitted genuine historical selections"
      operands <- forM (zip [601,603 :: Int] operandTerms) $ \(generation,term) -> do
        sealed <- sealWorldValueDescriptor handles term
        let operandPath = rootB </> ("operand-" ++ show generation ++ ".cbor")
            body = encode sealed
            digest = SHA.hash body
        BS.writeFile operandPath body
        reader <- newWorldInputReader owner
        admitted <- readWorldCellOperandWithOwner reader environment facts operandPath digest (operandIdentity sealed)
        let artifact = worldCellOperandInterface admitted
            leaf = (exactUnit artifact,exactModule artifact)
            types = worldCellOperandTypes admitted
        unless (leaf == ("main","Tidepool.Session.Val.G" ++ show generation)
            && Map.keysSet types == Set.fromList [leaf,("main","Module")])
          (fail "carried operand control lost its exact leaf or passive nominal TYPE dependency")
        dependency <- maybe (fail "carried operand omitted nominal dependency") pure (Map.lookup ("main","Module") types)
        pure (WorldCellOperandRequest operandPath digest (operandIdentity sealed),artifact,worldTypeEntryArtifact dependency)
      (matching,foreignOperand,operandModule) <- case operands of
        [(first,firstLeaf,firstDependency),(second,secondLeaf,secondDependency)]
          | firstLeaf /= secondLeaf, firstDependency /= secondDependency ->
              pure (first,second,exactModule firstLeaf)
        _ -> fail "carried operand controls collapsed distinct issued leaves or historical TYPE versions"
      pure (Just (matching,foreignOperand,operandModule,operandTerms))
    rooted <- canonicalizePath rootB
    let typeOnlyCounters = ["finalized_core_admitted_seeds","finalized_core_encoding_attempts"
          ,"world.cell.canonical_body_acquisitions","world.cell.canonical_make_view_core_reads"]
        inspect compiler selected reference expression expected = do
          let query = WorldQueryRequest (worldInputsIdentity selected) reference
                (WorldScopedQuery (WorldObservationExpression (InspectionProvenance 1 "carried-import") expression))
                (rootB </> "query.bin")
          args <- decodeWorldArgs [WorldQuery query]
          answer <- (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest args) >=> finishCompletion) runBoundWorldQuery
          case deserialiseFromBytes decodeTerm (BL.fromStrict (BS.drop 12 answer)) of
            Right (remaining,TList [_,_,_,_,TList [TString "answer",TBytes payload]])
              | BL.null remaining,expected `BS.isInfixOf` payload -> pure ()
            other -> fail ("source-less observation did not typecheck: " ++ show other)
        typeOnly count action = do
          (_,counterEvidence,_) <- captureDiagnosticsWithCounters [(name,count) | name <- typeOnlyCounters] action
          forM_ typeOnlyCounters $ \counter ->
            unless (fmap sum (capturedDiagnosticCounterValues counterEvidence counter) == Just 0)
              (fail ("TYPE-only observation demanded Core or lacked complete evidence: " ++ counter))
    -- Only the activation annotation names CanonicalPartial. The consumer
    -- has neither an import nor a stored value to load that owner for it.
    forM_ originalCapture $ \(environment,_) -> do
      home <- maybe (fail "observation fixture lacks its defining module") pure
        (lookupHpt (hsc_HPT environment) (mkModuleName "CanonicalPartial"))
      family <- case [tycon | tycon <- typeEnvTyCons (md_types (hm_details home))
          , occNameString (nameOccName (tyConName tycon)) == "CanonicalFamily"] of
        [tycon] -> pure tycon
        _ -> fail "observation fixture lost CanonicalFamily"
      signature <- captureCheckedSignature environment "activation-input" (mkTyConApp family [boolTy])
      native <- worldFixtureTerm (toStrictByteString (encodeCheckedSignature signature))
      let fragment = observation ++ "sessionInput :: TidepoolActivationInput\nsessionInput = undefined\n"
          directory = rootB </> "annotation-only"
      createDirectory directory
      annotated <- lexicalWithObservation fragment (TList [TNull,native]) TNull [] parcel
      (path,_) <- writeWorldCellAdmissionPacket handles directory producer profile annotated
      selected <- readWorldInputsWithOwner owner path
      withRootedCompilerEnvironment rooted $ withQuietStdout $
        withResidentCompilerScopes [] $ \runScope ->
          replicateM_ 2 $ runScope (pure ()) $ \compiler -> do
            reference <- scopedEnsureWorld compiler (ExactInputsRequest (worldInputsIdentity selected)
              (CompleteExactInputs path)) >>= requireReady
            typeOnly 1 $ inspect compiler selected reference "sessionInput" "CanonicalFamily"
    withRootedCompilerEnvironment rooted $ withQuietStdout $
      withResidentCompilerScopes [] $ \runScope -> do
        predecessor <- runScope (pure ()) $ \compiler -> do
          reference <- scopedEnsureWorld compiler (ExactInputsRequest (worldInputsIdentity facts) (CompleteExactInputs packetPath))
            >>= requireReady
          typeOnly 2 $ forM_ ["(1 :: Int)","CanonicalPartialFacadeAgain.usePartial"] $ \expression ->
            inspect compiler facts reference expression "Int"
          when literalBash $ forM_ [("literal-bash-cold",119),("literal-bash-warm",120)] $ \(label,generation) -> do
            quoted <- compileDeclarationWith (\completed -> do
              let prepared = completedCompilerResult completed
                  pipeline = pprPipelineResult prepared
                  environment = prHscEnv pipeline
                  uses = allUses (tcg_dus (prTargetTcGblEnv pipeline))
                  bindings = pprOriginalBindings prepared
                  references = pprOriginalReferences prepared
                  targetOwner = tcg_mod (prTargetTcGblEnv pipeline)
              when (generation == 119 && fixtureCase == CarriedBashCase) $
                checkRootedPackageSelection (work </> "alternate-package.hi") (pprPackageSource prepared) environment
              targetFinalized <- maybe (fail "literal Bash lost its finalized target") pure
                (Map.lookup (moduleName targetOwner) (pprFinalizedModules prepared))
              let core = cg_binds (finalizedTidyGuts targetFinalized)
                  coreBindings = flattenBinds core
              coreRoot <- case [varName binder | (binder,_) <- coreBindings
                  , nameModule_maybe (varName binder) == Just targetOwner
                  , occNameString (nameOccName (varName binder)) == "retainedLiteral"] of
                [name] -> pure name
                _ -> fail "literal Bash finalized target lost its unique authored export"
              -- Lowering registers the exact recipe Names even when ordinary
              -- optimization later replaces the calls with helpers or bodies.
              forM_ [("Tidepool.QQ.Bash","bash"),("Tidepool.Command.Types","bashCommand"),("Tidepool.Data.Text","pack")] $ \(owner,occurrence) -> do
                home <- maybe (fail "literal Bash type uses lost their selected interface") pure
                  (lookupHpt (hsc_HPT environment) (mkModuleName owner))
                case [name | name <- concatMap availNames (mi_exports (hm_iface home))
                    , nameModule_maybe name == Just (mkModule (stringToUnit "main") (mkModuleName owner))
                    , occNameString (nameOccName name) == occurrence] of
                  [name] | name `elemNameSet` uses -> pure ()
                  _ -> fail ("literal Bash lowering lost its exact recipe type use: " ++ owner ++ "." ++ occurrence)
              let commandOwner = mkModule (stringToUnit "main") (mkModuleName "Tidepool.Command.Types")
                  coreReferences = Map.fromList [(varName binder,
                    map varName (nonDetEltsUniqSet (exprSomeFreeVars isId body))) | (binder,body) <- coreBindings]
                  reachableCore seen [] = seen
                  reachableCore seen (name:pending)
                    | name `Set.member` seen = reachableCore seen pending
                    | otherwise = reachableCore (Set.insert name seen)
                        (Map.findWithDefault [] name coreReferences ++ pending)
                  commandNames = Set.filter ((== Just commandOwner) . nameModule_maybe)
                    (reachableCore Set.empty [coreRoot])
                  boundCommands = Map.keysSet (Map.filter (\identity -> symbolUnit identity == "main"
                    && symbolModule identity == "Tidepool.Command.Types") bindings)
                  showNames = show . map (occNameString . nameOccName) . Set.toAscList
              stage <- maybe (fail "literal Bash lost its compiled World stage") pure
                (completedCompilerWorldStage completed)
              inputs <- bindWorldStageInputs stage Nothing
              selectedCommands <- withWorldStageCompilation inputs $ \current _ _ -> do
                let currentOwner = tcg_mod (prTargetTcGblEnv (pprPipelineResult current))
                    modules = pprModules current
                unless (currentOwner == targetOwner && map pmModule modules == [targetOwner])
                  (fail "literal Bash selected reference oracle requires its single actual target module")
                baseContext <- prepareCompilerProjectionContext current Map.empty currentOwner "retainedLiteral" [] Nothing
                context <- withWorldStageBindings inputs baseContext
                roots <- either (fail . show) pure (preparedTopIdentities modules)
                unless (projectionEntry context `elem` roots)
                  (fail "literal Bash prepared target lost its authored export root")
                pure (Set.fromList [varName identifier | identifier <- preparedTargetReferences context modules
                  , nameModule_maybe (varName identifier) == Just commandOwner])
              unless (not (Set.null selectedCommands) && commandNames == selectedCommands)
                (fail ("literal Bash optimized Core and selected native command references disagree; core="
                  ++ showNames commandNames ++ "; selected=" ++ showNames selectedCommands
                  ++ "; final-core=" ++ take 8192 (showSDocUnsafe (ppr core))))
              unless (selectedCommands `Set.isSubsetOf` boundCommands)
                (fail ("literal Bash selected command references lack native input custody: "
                  ++ showNames (selectedCommands `Set.difference` boundCommands)))
              forM_ (Map.toList bindings) $ \(name,identity) ->
                case (Map.lookup identity references,nameModule_maybe name >>= worldOriginalReferenceFor facts) of
                  (Just actual,Just expected) | actual == expected -> pure ()
                  _ -> fail "literal Bash optimized dependency lost its exact selected Original"
              putStrLn (label ++ ": exact recipe type uses=3; optimized originals=" ++ show (Map.elems bindings)))
              compiler facts reference rootB template Nothing label generation
              "retainedLiteral = [CanonicalPartialFacadeAgain.bash|$VAR `literal`|]"
            unless (isJust (completedCompilerWorldCompletion quoted))
              (fail "source-less literal Bash lost its completed World owner")
          _ <- compileDeclarationWith (\completed -> do
            completion <- maybe (fail "carried import lost its World completion") pure
              (completedCompilerWorldCompletion completed)
            let imports = worldCellExactImports (worldCompilerCompletionInputs completion)
                declared = [edges | (("main","Tidepool.Session.Lib.G121",False),edges) <- imports]
            case declared of
              [edges] | [(name,boot,unit) | (_,name,boot,unit) <- edges
                  , name `elem` names] == [("CanonicalPartialFacadeAgain",False,"main")] -> pure ()
              _ -> fail "carried lexical import was lost or its TYPE dependency became a lexical edge"
            let prepared = completedCompilerResult completed
                bindings = pprOriginalBindings prepared
                references = pprOriginalReferences prepared
                selected = [(name,identity) | (name,identity) <- Map.toList bindings
                  , symbolModule identity == "CanonicalPartialConsumer",symbolOccurrence identity == "usePartial"]
            case selected of
              [(name,identity)] | fmap (moduleNameString . moduleName) (nameModule_maybe name) == Just "CanonicalPartialConsumer"
                , Map.lookup identity references == (nameModule_maybe name >>= worldOriginalReferenceFor facts) -> pure ()
              _ -> fail "finalized imported global lost its exact Name/Original reference"
            unless (all ((/= "local") . occNameString . nameOccName) (Map.keys bindings))
              (fail "nominal external-reference recorder retained a locally bound variable")
            unless literalBash $ do
              stage <- maybe (fail "carried Original control lost its compiled stage") pure
                (completedCompilerWorldStage completed)
              inputs <- bindWorldStageInputs stage Nothing
              withWorldStageCompilation inputs $ \current recovery executor -> do
                let environment = prHscEnv (pprPipelineResult current)
                    owner = tcg_mod (prTargetTcGblEnv (pprPipelineResult current))
                    directory = rootB </> "carried-original-demand"
                createDirectory directory
                projection <- prepareCompilerProjectionContext current Map.empty owner scaffoldTargetName [] Nothing
                raw <- prepareOriginalProductsForRoots Nothing (pprNativeInputBasis current) (Just (pprReuseContext current))
                  (compilerPreparedBodies recovery) (Just (compilerOriginalProjections recovery)) executor
                  (Just inputs) environment (compilationScope <$> preparedExactCompilation current)
                  (pprProductInterfaces current) projection (Map.keysSet references) (pprModules current)
                interfaces <- newPreparedWorldInterfaceArtifacts inputs directory
                admitted <- admitCurrentOriginalProducts interfaces directory current
                  (withWorldStageInputs (Just inputs) raw)
                pending <- stageWorldProducts [] mempty interfaces directory inputs admitted
                let prior = Just (pendingWorldNative pending)
                inventory <- maybe (fail "World Original leaf demand lost its admitted inventory") pure
                  (preparedCurrentOriginalInventory admitted)
                let demand = requiredAdmittedOriginalPackageDemand (currentNativeInventory inventory) Set.empty
                forM_ selected $ \(_,identity) -> do
                  actual <- either (fail . show) pure (demand [ExternalOriginalReference identity])
                  unless (originalExternalPackageGlobals actual == [identity]
                      && Map.null (originalExternalPriorHomeGroups actual))
                    (fail "prior staged Original availability lost its external leaf demand")
                  unless (stagedOriginalReference prior identity == Map.lookup identity references)
                    (fail "prior staged Original demand changed its authenticated reference")
                  let missing = identity {symbolOccurrence="absentOriginalControl"}
                  unless (demand [ExternalOriginalReference missing] == Left (NativeInventoryMissingHomeBinding missing)
                      && stagedOriginalReference prior missing == Nothing)
                    (fail "prior staged Original demand fabricated another binder's authority")
            pure ()) compiler facts reference rootB template Nothing "nominal" 121
              "retainedCall local = CanonicalPartialFacadeAgain.usePartial local"
          pure reference
        forM_ operandSelection $ \(matching,foreignOperand,operandModule,operandTerms) -> do
          -- Checked operand authority crosses the carried lexical projection;
          -- each selected operand also carries its distinct nominal TYPE dependency.
          let operandTemplate = unlines
                [if line == "{{CELL_IMPORTS}}"
                  then "import qualified " ++ operandModule ++ " as FixtureOperand\n" ++ line
                  else line | line <- lines template]
              -- GHC's diagnostic renderer chooses typographic or ASCII quotes.
              -- Match the complete requested module at the diagnostic head.
              missingOperand diagnostic = any (`isPrefixOf` dMessage diagnostic)
                ["Could not find module ‘" ++ operandModule ++ "’"
                ,"Could not find module `" ++ operandModule ++ "'"]
          forM_ [("cold-missing-operand",Nothing,False)
                ,("cold-foreign-operand",Just foreignOperand,False)
                ,("matching-operand",Just matching,True)
                ,("missing-operand",Nothing,False)
                ,("foreign-operand",Just foreignOperand,False)] $ \(label,operand,accepted) ->
            runScope (pure ()) $ \compiler -> do
              reference <- scopedEnsureWorld compiler
                (ExactInputsRequest (worldInputsIdentity facts) (CompleteExactInputs packetPath)) >>= requireReady
              -- Parser planning correlates the operand seal without granting
              -- its module to a compiler consumer, even on a warm World.
              let expressionRecipe = WorldCellRecipe "(1 :: Int)" operandTemplate
              expressionArgs <- decodeWorldArgs [WorldCellPlan (fixtureWorldPlan facts expressionRecipe (operandRequestIdentity <$> operand) (rootB </> (label ++ "-expression.cbor")))]
              _ <- (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest expressionArgs) >=> finishCompletion)
                runBoundWorldCellPlan
              (outcome,diagnostics) <- captureDiagnostics $ try $
                compileDeclaration compiler facts reference rootB operandTemplate operand label 151
                  "operandProbe = (1 :: Int)"
              case (accepted,outcome) of
                (True,Right _) -> pure ()
                (True,Left failure) -> hPutStrLn stderr diagnostics >> fail (label ++ ": " ++ show (failure :: SomeException))
                (False,Right _) -> fail (label ++ " borrowed another operand's lexical authority")
                (False,Left failure)
                  | Just sourceErrors <- sourceFailureDiagnostics failure
                  , any missingOperand sourceErrors ->
                      hPutStrLn stderr (label ++ ": native declaration lacks its selected operand interface")
                  | otherwise -> hPutStrLn stderr diagnostics >> fail (label ++ ": " ++ show failure)
              scopedRunGhc compiler $ do
                environment <- getSession
                found <- liftIO (findImportedModule environment (mkModuleName operandModule) NoPkgQual)
                case found of
                  Found {} -> liftIO (fail (label ++ ": operation leaked its operand into caller Finder"))
                  _ -> pure ()
          -- A new realization over the same primary selection can reuse raw
          -- interfaces across END, but must decode its operand again.
          packet <- worldFixtureTerm =<< BS.readFile packetPath
          receipt <- case packet of
            TList (_:_:TBytes bytes:_) -> worldFixtureTerm bytes
            _ -> fail "carried import packet lost its restoration"
          commitment <- worldFixtureCID "carried-successor"
          next <- case receipt of
            TList (tag:version:_:fields) -> pure (encode (TList (tag:version:TBytes commitment:fields)))
            _ -> fail "carried import restoration lost its commitment"
          let path = rootB </> "carried-successor.cbor"
              noInputs = TList [TString "continue-originals",TList [],TList []]
          BS.writeFile path (encode (TList [TString "TPCWSUCC6",TBytes next,TList [],TList [],TList [],TList [],noInputs]))
          successor <- worldSuccessorFacts <$> readWorldSuccessorWithOwner owner facts path
          runScope (pure ()) $ \compiler -> do
            reference <- scopedEnsureWorld compiler (ExactInputsRequest (worldInputsIdentity successor)
              (SuccessorExactInputs (worldInputsIdentity facts) predecessor path)) >>= requireReady
            (_,diagnostics) <- captureDiagnostics $ compileDeclaration compiler successor reference rootB
              operandTemplate (Just matching) "successor-operand" 152 "operandProbe = (1 :: Int)"
            let counts prefix name = sum (counterValues (prefix ++ name) diagnostics)
                decoded = counts "exact_iface_decode_reads."
                reused = counts "exact_iface_decode_reuse."
            unless (reference /= predecessor && decoded operandModule == 1
                && all (\name -> decoded name == 0 && reused name > 0) ("CanonicalPartialConsumer":facadeNames))
              (fail ("successor decode counts (name, read, reused): "
                ++ show [(name,decoded name,reused name) | name <- operandModule:"CanonicalPartialConsumer":facadeNames]))
          -- Request admission captures the selected operand before compilation.
          -- Source qualification must not downsweep generated operand/prefix
          -- imports as ordinary workspace files.
          let sourceRoot = rootB </> "operand-source"
          createDirectory sourceRoot
          sourceFiles <- forM names $ \name -> do
            bytes <- BS.readFile (rootA </> name ++ ".hs")
            pure (BS8.pack (name ++ ".hs"),bytes)
          (sourcePath,_) <- writeWorldCellAdmissionPacketWithSources handles sourceRoot producer profile carried sourceFiles
          sourceOwner <- newExactInputOwner
          sourceFacts <- readWorldInputsWithOwner sourceOwner sourcePath
          forM_ [(0,"input"),(1,"sessionInput")] $ \(exposure,alias) -> do
            sealed <- sealWorldValueDescriptor handles (head operandTerms)
            exposed <- case sealed of
              TList (magic:_:fields) -> pure (TList (magic:TInt exposure:fields))
              _ -> fail "operand fixture lost its exposure field"
            let descriptor = sourceRoot </> (alias ++ ".cbor")
                bytes = encode exposed
                selectedOperand = WorldCellOperandRequest descriptor (SHA.hash bytes) (operandIdentity exposed)
            BS.writeFile descriptor bytes
            environment <- maybe (fail "ordinary operand control lacks its compiler capture") (pure . fst) originalCapture
            reader <- newWorldInputReader owner
            selected <- readWorldCellOperandWithOwner reader environment facts descriptor (SHA.hash bytes) (operandIdentity exposed)
            let aliasTemplate = unlines [if line == "{{CELL_DECLS}}"
                  then "class TidepoolCellExpression value where { __tidepoolCellExpression :: value -> Eff '[] () }\n"
                    ++ "instance TidepoolCellExpression Int where { __tidepoolCellExpression value = value `seq` pure () }\n"
                    ++ alias ++ " = FixtureOperand." ++ T.unpack (symbolOccurrence (worldBindingSymbol (worldCellOperandBinding selected))) ++ "\n" ++ line
                  else line | line <- lines operandTemplate]
            forM_ [("plain",packetPath,facts,""),("source",sourcePath,sourceFacts,"import CanonicalPartialConsumer\n")] $
              \(label,selectedPath,selectedFacts,imports) -> runScope (pure ()) $ \compiler -> do
                hPutStrLn stderr ("carried operand source control starting: " ++ label ++ "-" ++ alias)
                reference <- scopedEnsureWorld compiler (ExactInputsRequest (worldInputsIdentity selectedFacts)
                  (CompleteExactInputs selectedPath)) >>= requireReady
                let directory = sourceRoot </> (label ++ "-" ++ alias)
                    recipe = WorldCellRecipe (imports ++ "operandPrefix = (1 :: Int)\n" ++ alias ++ " `seq` operandPrefix") aliasTemplate
                createDirectory directory
                planArgs <- decodeWorldArgs [WorldCellPlan (fixtureWorldPlan selectedFacts recipe (Just (operandRequestIdentity selectedOperand)) (directory </> "plan.cbor"))]
                plan <- (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest planArgs) >=> finishCompletion) runBoundWorldCellPlan
                -- Repack only after planning: both the sealed arena endpoint and
                -- receiving TYPE paths change, while the exact row facts remain.
                relocated <- aliasWorldValueOperand directory (head operandTerms)
                relocatedExposure <- case relocated of
                  TList (magic:_:fields) -> pure (TList (magic:TInt exposure:fields))
                  _ -> fail "repacked operand lost its exposure field"
                repacked <- sealWorldValueDescriptor handles relocatedExposure
                let repackedPath = directory </> "repacked-operand.cbor"
                    repackedBytes = encode repacked
                    repackedSHA = SHA.hash repackedBytes
                    repackedIdentity = operandIdentity repacked
                    repackedOperand = WorldCellOperandRequest repackedPath repackedSHA repackedIdentity
                unless (repackedSHA /= SHA.hash bytes && repackedIdentity == operandRequestIdentity selectedOperand)
                  (fail "post-plan operand repacking did not separate physical and semantic identity")
                BS.writeFile repackedPath repackedBytes
                let ordinal = if null imports then 1 else 2
                let slots = (if null imports then [] else [(0,PlannedPrologue 161)])
                      ++ [(fromIntegral (ordinal-1),PlannedDeclaration 162),(fromIntegral ordinal,PlannedExpression)]
                    question = WorldCellPrepareRequest (worldInputsIdentity selectedFacts) reference recipe (Just repackedOperand)
                      plan (BS.replicate 32 25) 161 slots directory (directory </> "prepared.cbor") [] []
                when (label == "plain" && alias == "input") $ do
                  let refuseOperand selected expected = do
                        rejectedArgs <- decodeWorldArgs [WorldCellPrepare question
                          {worldCellPrepareOperand=Just selected}]
                        (refused,refusalLog) <- captureDiagnostics $ try $
                          (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest rejectedArgs)
                            >=> finishCompletion) $ \request ->
                              boundWorldCellPreparation request >>= either throwIO (const (pure ()))
                        hPutStrLn stderr refusalLog
                        unless (case refused of
                            Left exception -> case fromException (exception :: SomeException) of
                              Just refusal -> (refusal :: WorldCellRefusal) == expected
                              _ -> False
                            Right () -> False)
                          (fail "preparation accepted a missing or changed current operand")
                        unless (counterValues "world.cell.admission_parses" refusalLog == [1])
                          (fail "operand refusal did not reparse its authenticated receipt")
                  refuseOperand (WorldCellOperandRequest (descriptor ++ ".missing") (SHA.hash bytes) (operandIdentity exposed)) WorldCellUnavailable
                  bracket_ (BS.appendFile descriptor (BS8.pack "changed"))
                    (BS.writeFile descriptor bytes)
                    (refuseOperand selectedOperand WorldCellCorrupt)
                  -- The same genuine input owners and valid physical seal cannot
                  -- substitute another exposure under the already-issued plan.
                  changedExposure <- case repacked of
                    TList (magic:_:fields) -> pure (TList (magic:TInt 1:fields))
                    _ -> fail "repacked operand lost its closed descriptor"
                  let changedPath = directory </> "changed-exposure.cbor"
                      changedBytes = encode changedExposure
                  unless (operandIdentity changedExposure /= repackedIdentity)
                    (fail "exposure negative control did not change semantic identity")
                  BS.writeFile changedPath changedBytes
                  refuseOperand (WorldCellOperandRequest changedPath (SHA.hash changedBytes) repackedIdentity) WorldCellCorrupt
                  refuseOperand (WorldCellOperandRequest changedPath (SHA.hash changedBytes) (operandIdentity changedExposure)) WorldCellCorrupt
                args <- decodeWorldArgs [WorldCellPrepare question]
                (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest args) >=> finishCompletion) $ \request -> do
                  -- Bound request admission has already checked the plan and
                  -- captured this operand. Stages must consume that same owner.
                  removeFile descriptor
                  removeFile repackedPath
                  completed <- (prepareWorldCell request >>= either (fail . show) pure)
                    `finally` BS.writeFile descriptor bytes
                  unless (length completed == length slots) (fail "operand expression lost a completed stage")
                  inputs <- maybe (fail "operand expression lost its input facts") pure
                    (preparedCompilationWorldInputs (last completed))
                  unless (any ((== operandModule) . exactModule . fst) (worldCellTypeInterfaces inputs))
                    (fail "operand expression lost its exact TYPE interface")
                  when (label == "source") $ do
                    selections <- forM completed $ \completion -> do
                      current <- maybe (fail "source stage lost its input facts") pure
                        (preparedCompilationWorldInputs completion)
                      case worldCellSourceSelection current of
                        Nothing -> pure []
                        Just selection -> do
                          let evidence = selectedOriginalEvidence selection
                              selectedOwners = Set.fromList [key | (key,_,_,_) <- selectedOriginalRows selection]
                              incoming = [(qualifier,name,boot,unit)
                                | ((sourceUnit,source,_),edges) <- worldCellExactImports current
                                , (sourceUnit,source) `Set.notMember` selectedOwners
                                , (qualifier,name,boot,unit) <- edges
                                , (unit,name) `Set.member` selectedOwners]
                              captured = worldCellSources current
                          unless (WorldSources.verifySources captured (dependencySources evidence) == Right ()
                              && WorldSources.verifyResolutions captured (dependencyResolutions evidence) == Right ())
                            (fail "selected sources or resolutions do not belong to the completed World stage")
                          forM_ incoming $ \(qualifier,name,boot,unit) -> do
                            source <- case [dependencyModuleSource node | node <- dependencyModules evidence
                                , dependencyModuleUnit node == unit,dependencyModuleName node == name
                                , dependencyModuleBoot node == boot] of
                              [path] -> pure path
                              _ -> fail "incoming canonical import lost its unique source owner"
                            case [resolution | resolution <- dependencyResolutions evidence
                                , dependencyResolutionQualifier resolution == qualifier
                                , dependencyResolutionModule resolution == name
                                , dependencyResolutionBoot resolution == boot] of
                              [resolution] | dependencyResolutionSelected resolution == Just source
                                , null (dependencyResolutionCandidates resolution)
                                , WorldSources.verifyResolutions (worldCellSources current) [resolution] == Right () -> pure ()
                              _ -> fail ("incoming canonical import omitted its resolution witness: " ++ name)
                          pure incoming
                    unless (any (any (\(_,name,_,_) -> name == "CanonicalPartialFacadeAgain")) selections)
                      (fail "source history omitted its standalone canonical root")
                  mapM_ (commitPreparedWorldDependencies request) completed
          -- Canonical TYPE dependencies remain authenticated inputs while a
          -- fresh source module crosses prologue, declaration and execution.
          forM_ originalCapture $ \(_,fixture) -> do
            let memoRoot = rootB </> "source-memo"
                freshSource = BS8.unlines
                  ["module CarriedFreshSource where", "import CanonicalPartialFacadeAgain ()"
                  ,"data FreshToken = FreshToken Int"
                  ,"{-# INLINE freshCall #-}","freshCall :: Int -> FreshToken"
                  ,"freshCall value = FreshToken (value + 1)"
                  ,"freshResult :: FreshToken -> Int","freshResult (FreshToken value) = value"]
            createDirectory memoRoot
            (_,typeParcel) <- writeGenuineMetadataScopeWithContext
              [last facadeNames] [last facadeNames] rootA fixture
            memoParcel <- lexical [carriedLine] typeParcel
            (memoPath,_) <- writeWorldCellAdmissionPacketWithSources handles memoRoot producer profile memoParcel
              [("CarriedFreshSource.hs",freshSource)]
            memoOwner <- newExactInputOwner
            memoFacts <- readWorldInputsWithOwner memoOwner memoPath
            runScope (pure ()) $ \compiler -> do
              hPutStrLn stderr "carried source memo control starting"
              memoReference <- scopedEnsureWorld compiler
                (ExactInputsRequest (worldInputsIdentity memoFacts) (CompleteExactInputs memoPath)) >>= requireReady
              let source = unlines ["import CarriedFreshSource", "{-# INLINE retainedMemo #-}"
                    ,"retainedMemo value = freshCall value","let memoAnswer = freshResult (retainedMemo 7)"]
                  recipe = WorldCellRecipe source template
                  directory = memoRoot </> "stages"
              createDirectory directory
              planArgs <- decodeWorldArgs [WorldCellPlan (fixtureWorldPlan memoFacts recipe Nothing (directory </> "plan.cbor"))]
              plan <- (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest planArgs)
                >=> finishCompletion) runBoundWorldCellPlan
              let question = WorldCellPrepareRequest (worldInputsIdentity memoFacts) memoReference recipe Nothing plan
                    (BS.replicate 32 24) 141 [(0,PlannedPrologue 141),(1,PlannedDeclaration 142),(2,PlannedBind 143)]
                    directory (directory </> "prepared.cbor") [] []
              args <- decodeWorldArgs [WorldCellPrepare question]
              selectedPrefix <- (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest args) >=> finishCompletion) $ \request -> do
                (completed,counters,diagnostics) <- captureDiagnosticsWithCounters
                  [("world.cell.source_frontends.main:CarriedFreshSource",32)
                  ,("world.cell.prior_source_preparations",128)
                  ,("phase_hydration.available_pre_knot_missing.main:CarriedFreshSource",128)] (prepareWorldCell request)
                completions <- either (fail . (("carried source memo refused: " ++) . show)) pure completed
                  `onException` hPutStrLn stderr diagnostics
                unless (length completions == 3
                    && fmap sum (capturedDiagnosticCounterValues counters "world.cell.source_frontends.main:CarriedFreshSource") == Just 1
                    && maybe False ((> 0) . sum) (capturedDiagnosticCounterValues counters "world.cell.prior_source_preparations"))
                  (fail ("carried source did not retain and reuse its completed source version: " ++ diagnostics))
                missing <- maybe (fail "completed prefix did not report its available ordinary source selection") pure
                  (capturedDiagnosticCounterValues counters "phase_hydration.available_pre_knot_missing.main:CarriedFreshSource")
                unless (sum missing > 0) (fail "completed ordinary source was not selected from an absent Available home")
                selectedInputs <- maybe (fail "completed prefix observation lost its real World inputs") pure
                  (preparedCompilationWorldInputs (last completions))
                let selected = worldCellSelectedInterfaces selectedInputs
                    retainedOwner = mkModule (stringToUnit "main") (mkModuleName "Tidepool.Session.Lib.G142")
                artifact <- case [artifact | (artifact,home) <- hydratedExactInterfaces selected
                    , mi_module (hm_iface home) == retainedOwner] of
                  [actual] -> pure actual
                  _ -> fail "completed prefix lacks its unique selected main:Tidepool.Session.Lib.G142"
                (_,home) <- either fail pure (hydratedInterfaceProduct selected artifact)
                identifier <- case [value | value <- typeEnvIds (md_types (hm_details home))
                    , occNameString (nameOccName (varName value)) == "retainedMemo"] of
                  [actual] -> pure actual
                  _ -> fail "completed prefix main:Tidepool.Session.Lib.G142 lacks retainedMemo"
                unless (isJust (maybeUnfoldingTemplate (realIdUnfolding identifier)))
                  (fail "completed prefix main:Tidepool.Session.Lib.G142.retainedMemo lacks its dependent INLINE unfolding")
                let inspect seen [] = pure seen
                    inspect seen (value:pending)
                      | varName value `Set.member` seen = inspect seen pending
                      | otherwise = do
                          let reached = Set.insert (varName value) seen
                          case isDataConWorkId_maybe value of
                            Just constructor | occNameString (nameOccName (dataConName constructor)) == "FreshToken" -> do
                              unless (fmap (moduleNameString . moduleName) (nameModule_maybe (dataConName constructor)) == Just "CarriedFreshSource"
                                && case map scaledThing (dataConOrigArgTys constructor) of
                                  [field] -> eqType field intTy
                                  _ -> False)
                                (fail "completed prefix dependent unfolding has stale main:CarriedFreshSource.FreshToken fields")
                              inspect reached pending
                            _ -> case maybeUnfoldingTemplate (realIdUnfolding value) of
                              Nothing -> inspect reached pending
                              Just body -> inspect reached
                                ([dependency | dependency <- nonDetEltsUniqSet (exprSomeFreeVars isId body)
                                  , Just owner <- [nameModule_maybe (varName dependency)]
                                  , moduleUnit owner == stringToUnit "main"] ++ pending)
                reached <- inspect Set.empty [identifier]
                unless (any (\name -> occNameString (nameOccName name) == "FreshToken"
                    && fmap (moduleNameString . moduleName) (nameModule_maybe name) == Just "CarriedFreshSource") (Set.toList reached))
                  (fail "completed prefix main:Tidepool.Session.Lib.G142.retainedMemo did not force FreshToken(Int)")
                hPutStrLn stderr ("completed prefix unfolding: main:Tidepool.Session.Lib.G142.retainedMemo -> main:CarriedFreshSource.FreshToken(Int); absent Available home selections=" ++ show (sum missing))
                mapM_ (commitPreparedWorldDependencies request) completions
                pure selected
              let changedRoot = memoRoot </> "changed-current-dependency"
                  changedPath = changedRoot </> "CarriedFreshSource.hs"
              createDirectory changedRoot
              writeFile changedPath (unlines
                ["module CarriedFreshSource where","data FreshToken = FreshToken Bool"
                ,"freshCall :: Int -> FreshToken","freshCall value = FreshToken (value > 0)"
                ,"freshResult :: FreshToken -> Int","freshResult (FreshToken value) = if value then 1 else 0"
                ,"result :: Int","result = freshResult (freshCall 7)"])
              changed <- scopedCompile compiler (PreparedProducts Nothing) Set.empty CertifyHomeProductsCompile
                Nothing changedPath [changedRoot] Nothing
              let originalEnvironment = hydratedExactEnvironment selectedPrefix
                  changedEnvironment = prHscEnv (pprPipelineResult changed)
                  issuer environment = (nsUniqChar (hsc_NC environment),nsNames (hsc_NC environment))
              unless (issuer originalEnvironment == issuer changedEnvironment)
                (fail "crossed CarriedFreshSource dependency was not produced in the same compiler NameCache")
              actual <- maybe (fail "changed current dependency lacks main:CarriedFreshSource") pure
                (lookupHpt (hsc_HPT changedEnvironment) (mkModuleName "CarriedFreshSource"))
              unless (mi_module (hm_iface actual) == mkModule (stringToUnit "main") (mkModuleName "CarriedFreshSource"))
                (fail "changed current dependency has another full compiler owner")
              case [constructor | tycon <- typeEnvTyCons (md_types (hm_details actual))
                  , occNameString (nameOccName (tyConName tycon)) == "FreshToken"
                  , constructor <- tyConDataCons tycon] of
                [constructor] -> unless (case map scaledThing (dataConOrigArgTys constructor) of
                    [field] -> eqType field boolTy
                    _ -> False)
                  (fail "genuine changed main:CarriedFreshSource.FreshToken did not expose a Bool field")
                _ -> fail "genuine changed main:CarriedFreshSource.FreshToken lacks one constructor"
              -- A controlled crossing of two genuine produced dependencies.
              -- It does not assert that this environment is issued by SOURCE.
              _ <- bindHydratedInterfacePhase selectedPrefix originalEnvironment
              let crossed = hscUpdateHPT (\table -> addToHpt table (mkModuleName "CarriedFreshSource") actual)
                    originalEnvironment
              refused <- try (bindHydratedInterfacePhase selectedPrefix crossed)
              case refused of
                Left (InterfacePhaseHomeConflict owner (PhaseHomeMetadataMismatch {phaseConflictOperation=BindHydratedPhase,phaseConflictExpected=expected,phaseConflictObserved=present}))
                  | owner == ("main","CarriedFreshSource")
                  , phaseHomeOwner expected == owner
                  , phaseHomeOwner present == owner
                  , phaseHomeSourceKind expected == phaseHomeSourceKind present
                  , phaseHomeFingerprint expected /= phaseHomeFingerprint present -> pure ()
                Left failure -> fail ("changed current dependency lost its typed conflict: " ++ show (failure :: InterfaceInputFailure))
                Right _ -> fail "completed prefix accepted a genuine competing Bool dependency for FreshToken(Int)"
              hPutStrLn stderr "completed prefix crossed dependency: unchanged selected context accepted; genuine main:CarriedFreshSource.FreshToken(Bool) refused"
          -- The same text is newly authored in this second World. It must not
          -- borrow the carried import's source-less privilege.
          authored <- lexical [] parcel
          let authoredRoot = rootB </> "authored"
          createDirectory authoredRoot
          (authoredPath,_) <- writeWorldCellAdmissionPacket handles authoredRoot producer profile authored
          authoredOwner <- newExactInputOwner
          authoredFacts <- readWorldInputsWithOwner authoredOwner authoredPath
          runScope (pure ()) $ \compiler -> do
            hPutStrLn stderr "carried authored-source refusal control starting"
            authoredReference <- scopedEnsureWorld compiler
              (ExactInputsRequest (worldInputsIdentity authoredFacts) (CompleteExactInputs authoredPath)) >>= requireReady
            (refused,sourceDiagnostics) <- captureDiagnostics $ try $ compileDeclaration compiler authoredFacts authoredReference
              authoredRoot template Nothing "current" 131 (carriedLine ++ "\nretainedCall local = CanonicalPartialFacadeAgain.usePartial local")
            case refused of
              Left failure
                | Just WorldCellUnavailable <- fromException failure
                , "world input acquisition rejected: world carried import" `isInfixOf` sourceDiagnostics
                , "current source import lacks captured source" `isInfixOf` sourceDiagnostics -> pure ()
                | otherwise -> hPutStrLn stderr sourceDiagnostics >> throwIO (failure :: SomeException)
              Right _ -> fail "newly authored import silently reused the source-less carried interface"
        when (fixtureCase == MixedBashInputsCase) $ do
          libraryFiles <- captureWorldSourceFiles libraryRoot libraryRoot
          effectsFiles <- captureWorldSourceFiles effectsRoot effectsRoot
          parentClosure <- worldImportCandidateMergeLaws scope
          let physicalFixtureNames = Set.fromList
                [("main",map (\character -> if character == pathSeparator then '.' else character)
                  (dropExtension (BS8.unpack relative)))
                | (relative,_) <- effectsFiles,takeExtension (BS8.unpack relative) `elem` [".hs",".lhs"]]
              expectedParentRows expectedScope = fmap sort $ forM
                [key | key <- Map.keys parentClosure,key `Set.member` physicalFixtureNames] $ \key -> do
                  proof <- maybe (fail "physical-parent oracle lost its genuine proof") pure
                    (Map.lookup key (scopeModuleInterfaceProofs expectedScope))
                  let (artifact,_,_) = canonicalInterfaceInput proof
                  pure (key,canonicalCertificateSha256 proof,exactSha256 artifact,canonicalSourceSha256 proof)
              inspectParentReceipt expectedScope completed = do
                expectedRows <- expectedParentRows expectedScope
                completion <- maybe (fail "reached physical child lost its World completion") pure
                  (completedCompilerWorldCompletion completed)
                let inputs = worldCompilerCompletionInputs completion
                    selectedRows = maybe [] selectedOriginalRows (worldCellSourceSelection inputs)
                    freshEdges = [(unit,name,boot) | (("main","FreshParent",False),edges) <- worldCellExactImports inputs
                      ,(_,name,boot,unit) <- edges,unit == "main"]
                    expectedEdges = [("main","Tidepool.Duration",False),("main","Tidepool.Effects.Core",False)]
                unless (sort selectedRows == expectedRows && sort freshEdges == sort expectedEdges)
                  (fail ("reached physical child changed its complete resident-invocation receipt: " ++ show (selectedRows,freshEdges,expectedRows)))
                let types = worldCellTypeInterfaces inputs
                    keys = [(exactUnit artifact,exactModule artifact) | (artifact,_) <- types]
                unless (length keys == Set.size (Set.fromList keys)
                    && all (`elem` keys) [("main","Tidepool.Duration"),("main","Tidepool.Effects.Core")])
                  (fail "reached physical child lost its exact TYPE roster")
                forM_ types $ \(artifact,body) -> do
                  proof <- maybe (fail "World TYPE receipt gained an unauthenticated owner") pure
                    (Map.lookup (exactUnit artifact,exactModule artifact) (scopeModuleInterfaceProofs expectedScope))
                  let (expected,_,_) = canonicalInterfaceInput proof
                  unless (exactSha256 artifact == exactSha256 expected && artifactSha256 body == exactSha256 artifact)
                    (fail "World TYPE receipt changed its authenticated bytes")
              inspectRecipeReceipt first expectedScope expectation selected completed = do
                let selectedNames = case expectation of
                      SelectedPhysicalRecipeReceipt -> map fst recipeSources
                      _ -> ["Tidepool.Data.Text"]
                    physical = case expectation of
                      SelectedPhysicalRecipeReceipt -> selectedNames
                      FreshRecipePhysicalTextReceipt -> selectedNames
                      FreshRecipeSourcelessTextReceipt -> []
                    sourceless = case expectation of
                      FreshRecipeSourcelessTextReceipt -> selectedNames
                      _ -> []
                    targetImport = case expectation of
                      SelectedPhysicalRecipeReceipt -> last facadeNames
                      _ -> "Tidepool.QQ.Bash"
                completion <- maybe (fail "Bash recipe lost its completed World receipt") pure
                  (completedCompilerWorldCompletion completed)
                let inputs = worldCompilerCompletionInputs completion
                    sourceRows = maybe [] selectedOriginalRows (worldCellSourceSelection inputs)
                    sourceKeys = [key | (key,_,_,_) <- sourceRows]
                    imports = worldCellExactImports inputs
                    types = worldCellTypeInterfaces inputs
                    typeKeys = [(exactUnit artifact,exactModule artifact) | (artifact,_) <- types]
                    expectedTypes = Map.fromList [((exactUnit artifact,exactModule artifact),artifact)
                      | (artifact,_,_) <- scopeInterfaces expectedScope]
                    prepared = completedCompilerResult completed
                    target = tcg_mod (prTargetTcGblEnv (pprPipelineResult prepared))
                    targetKey = (unitString (moduleUnit target),moduleNameString (moduleName target),False)
                    targetEdges = [edge | (owner,edges) <- imports,owner == targetKey,edge <- edges]
                    recipeEdges = [(owner,sort edges) | (owner,edges) <- imports
                      , let (unit,name,_) = owner,unit == "main",name `elem` map fst recipeSources]
                    references = pprOriginalReferences prepared
                    selectedEvidence = maybe [] (dependencyModules . selectedOriginalEvidence) (worldCellSourceSelection inputs)
                    freshEvidence = preparedFreshDependencies prepared
                    freshModules = dependencyModules freshEvidence
                    ownerKey node = (dependencyModuleUnit node,dependencyModuleName node,dependencyModuleBoot node)
                    moduleFacts nodes = sort
                      [(if ownerKey node == targetKey then Nothing else Just (ownerKey node),sort
                        [(dependencyImportQualifier edge,dependencyImportName edge,dependencyImportBoot edge
                          ,dependencyImportSelected edge) | edge <- dependencyModuleImports node])
                      | node <- nodes,dependencyModuleUnit node == "main"
                      , dependencyModuleName node `elem` (moduleNameString (moduleName target) : map fst recipeSources)]
                    requireModule domain nodes name = case [node | node <- nodes,ownerKey node == ("main",name,False)] of
                      [node] -> pure node
                      actual -> fail ("Bash receipt lacks unique module; domain=" ++ domain ++ "; owner=main:" ++ name
                        ++ "; actual=" ++ show (map ownerKey actual))
                    requireExactEdge owner edge = do
                      let actual = [row | (key,rows) <- imports,key == ("main",owner,False),row <- rows]
                      unless (edge `elem` actual) (fail ("Bash receipt lacks exact carried edge; owner=main:" ++ owner
                        ++ "; expected=" ++ show edge ++ "; actual=" ++ show actual))
                    requireSourceEdge domain nodes owner child qualifier = do
                      source <- requireModule domain nodes owner
                      destination <- requireModule domain nodes child
                      let actual = [edge | edge <- dependencyModuleImports source
                            , dependencyImportQualifier edge == qualifier,dependencyImportName edge == child
                            , not (dependencyImportBoot edge)]
                      unless (case actual of
                          [edge] -> dependencyImportSelected edge == Just (dependencyModuleSource destination)
                          _ -> False)
                        (fail ("Bash receipt lacks physical source edge; domain=" ++ domain ++ "; owner=main:" ++ owner
                          ++ "; child=main:" ++ child ++ "; destination=" ++ show (dependencyModuleSource destination)
                          ++ "; actual=" ++ show [(dependencyImportQualifier edge,dependencyImportName edge
                            ,dependencyImportBoot edge,dependencyImportSelected edge) | edge <- actual]))
                    recipeQualifier child = do
                      proof <- maybe (fail "shipped QQ recipe lacks its genuine canonical proof") pure
                        (Map.lookup ("main","Tidepool.QQ.Bash") (scopeModuleInterfaceProofs scope))
                      declared <- maybe (fail "shipped QQ recipe lacks canonical imports") pure (canonicalSourceImports proof)
                      case [qualifier | (qualifier,name,False,Just "main") <- declared,name == child] of
                        [qualifier] -> pure qualifier
                        _ -> fail ("shipped QQ recipe lacks unique ordinary main-unit child: " ++ child)
                    requireFreshBytes name path = do
                      node <- requireModule "fresh-source" freshModules name
                      shipped <- maybe (fail ("Bash fixture lacks shipped source bytes: " ++ path)) pure
                        (lookup (BS8.pack path) libraryFiles)
                      proof <- maybe (fail ("shipped Bash source lacks its canonical proof: " ++ name)) pure
                        (Map.lookup ("main",name) (scopeModuleInterfaceProofs scope))
                      let actual = [dependencySourceSha256 source | source <- dependencySources freshEvidence
                            , dependencySourcePath source == dependencyModuleSource node]
                      unless (actual == [digest shipped] && digest shipped == canonicalSourceSha256 proof)
                        (fail ("Bash fresh-source receipt changed source bytes; owner=main:" ++ name
                          ++ "; actual=" ++ show actual))
                unless (length sourceKeys == Set.size (Set.fromList sourceKeys)
                    && all (\name -> ("main",name) `elem` sourceKeys) physical
                    && all (\name -> ("main",name) `notElem` sourceKeys) sourceless)
                  (fail "Bash recipe changed its physical/source-less source receipt")
                forM_ sourceRows $ \row@(key,_,_,_) -> do
                  proof <- maybe (fail "Bash source receipt gained an unauthenticated owner") pure
                    (Map.lookup key (scopeModuleInterfaceProofs expectedScope))
                  let (artifact,_,_) = canonicalInterfaceInput proof
                  unless (row == (key,canonicalCertificateSha256 proof,exactSha256 artifact,canonicalSourceSha256 proof))
                    (fail "Bash source receipt changed its exact Original association")
                let expectedSources = sort [(dependencyModuleSource node,sha)
                      | ((unit,name),_,_,sha) <- sourceRows
                      , node <- selectedEvidence,ownerKey node == (unit,name,False)]
                    actualSources = [(dependencySourcePath row,dependencySourceSha256 row)
                      | sourceSelection <- maybe [] pure (worldCellSourceSelection inputs)
                      , row <- dependencySources (selectedOriginalEvidence sourceSelection)]
                unless (length expectedSources == length sourceRows && actualSources == expectedSources)
                  (fail "Bash selected receipt changed its ordered logical source paths or authenticated bytes")
                commandQualifier <- recipeQualifier "Tidepool.Command.Types"
                textQualifier <- recipeQualifier "Tidepool.Data.Text"
                case expectation of
                  SelectedPhysicalRecipeReceipt -> do
                    requireExactEdge (moduleNameString (moduleName target)) (DependencyUnqualified,targetImport,False,"main")
                    requireSourceEdge "selected-physical" selectedEvidence "Tidepool.QQ.Bash" "Tidepool.Command.Types" commandQualifier
                    requireSourceEdge "selected-physical" selectedEvidence "Tidepool.QQ.Bash" "Tidepool.Data.Text" textQualifier
                    unless (all ((/= ("main","Tidepool.QQ.Bash",False)) . fst) imports
                        && all ((/= ("main","Tidepool.QQ.Bash",False)) . ownerKey) freshModules)
                      (fail "Bash selected-physical QQ leaked into exact-import or fresh-source receipt")
                  _ -> do
                    requireSourceEdge "fresh-source" freshModules (moduleNameString (moduleName target)) targetImport DependencyUnqualified
                    requireSourceEdge "fresh-source" freshModules "Tidepool.QQ.Bash" "Tidepool.Command.Types" commandQualifier
                    requireExactEdge "Tidepool.QQ.Bash" (textQualifier,"Tidepool.Data.Text",False,"main")
                    requireFreshBytes "Tidepool.QQ.Bash" "Tidepool/QQ/Bash.hs"
                    requireFreshBytes "Tidepool.Command.Types" "Tidepool/Command/Types.hs"
                    unless (all (\name -> ("main",name) `notElem` sourceKeys) ["Tidepool.QQ.Bash","Tidepool.Command.Types"]
                        && all (\(_,name,_,_) -> name /= "Tidepool.Command.Types")
                          [edge | (key,edges) <- imports,key == ("main","Tidepool.QQ.Bash",False),edge <- edges]
                        && all (\edge -> dependencyImportName edge /= "Tidepool.Data.Text")
                          [edge | node <- freshModules,ownerKey node == ("main","Tidepool.QQ.Bash",False)
                            ,edge <- dependencyModuleImports node])
                      (fail "Bash fresh/selected recipe edge leaked into the wrong receipt domain")
                case expectation of
                  FreshRecipePhysicalTextReceipt -> do
                    text <- requireModule "selected-physical" selectedEvidence "Tidepool.Data.Text"
                    let incoming = [dependencyResolutionSelected row
                          | selectedSource <- maybe [] pure (worldCellSourceSelection inputs)
                          , row <- dependencyResolutions (selectedOriginalEvidence selectedSource)
                          , dependencyResolutionQualifier row == textQualifier
                          , dependencyResolutionModule row == "Tidepool.Data.Text"
                          , not (dependencyResolutionBoot row)]
                    unless (incoming == [Just (dependencyModuleSource text)])
                      (fail "the fresh Bash importer lost its incoming resolution for the selected Text root")
                  _ -> pure ()
                forM_ physical $ \name -> void (requireModule "selected-physical" selectedEvidence name)
                forM_ sourceless $ \name -> unless
                  (all ((/= ("main",name,False)) . ownerKey) selectedEvidence
                    && all ((/= ("main",name,False)) . ownerKey) freshModules)
                  (fail ("Bash source-less selected input gained a physical module receipt: main:" ++ name))
                unless (length typeKeys == Set.size (Set.fromList typeKeys)
                    && all (\name -> ("main",name) `elem` typeKeys) selectedNames)
                  (fail "Bash recipe lost its selected TYPE receipt")
                forM_ types $ \(artifact,body) -> do
                  expected <- maybe (fail "Bash TYPE receipt gained an unissued input owner") pure
                    (Map.lookup (exactUnit artifact,exactModule artifact) expectedTypes)
                  unless (exactSha256 artifact == exactSha256 expected
                      && exactRequirements artifact == exactRequirements expected
                      && artifactSha256 body == exactSha256 artifact)
                    (fail "Bash TYPE receipt changed its authenticated bytes or requirements")
                forM_ selectedNames $ \name -> do
                  expected <- maybe (fail "Bash recipe lacks its selected Original input") pure
                    (worldOriginalReferenceFor selected (actualOwner name))
                  let actual = [reference | (symbol,reference) <- Map.toList references
                        , symbolUnit symbol == "main",symbolModule symbol == T.pack name]
                  unless (not (null actual) && all (== expected) actual)
                    (fail "Bash completed native inputs changed their selected Original reference")
                forM_ [name | (name,_) <- recipeSources,name `notElem` selectedNames] $ \name ->
                  unless (all (\symbol -> symbolUnit symbol /= "main" || symbolModule symbol /= T.pack name)
                      (Map.keys references))
                    (fail "fresh Bash source acquired a prior native Original")
                let exactImportReceipt = (sort targetEdges,sort recipeEdges)
                    moduleReceipts = (moduleFacts selectedEvidence,moduleFacts freshModules)
                    typeReceipt = sort [(exactUnit artifact,exactModule artifact,exactSha256 artifact,artifactSha256 body)
                      | (artifact,body) <- types]
                    receipt = (worldCellSourceSelection inputs,exactImportReceipt,moduleReceipts,typeReceipt,Map.toAscList references)
                previous <- readIORef first
                case previous of
                  Nothing -> writeIORef first (Just receipt)
                  Just expected -> unless (receipt == expected)
                    (fail "Bash completed receipt changed across repeated resident invocations")
              recipeSources = [("Tidepool.QQ.Bash","Tidepool/QQ/Bash.hs")
                ,("Tidepool.Command.Types","Tidepool/Command/Types.hs")
                ,("Tidepool.Data.Text","Tidepool/Data/Text.hs")]
              omittedLibrary = map (BS8.unpack . fst) libraryFiles
              quoted = "boundaryLiteral = [CanonicalPartialFacadeAgain.bash|$VAR `literal`|]"
              direct = "boundaryLiteral = [bash|$VAR `literal`|]"
              directImport = "import Tidepool.QQ.Bash (bash)"
              actualOwner name = mkModule (stringToUnit "main") (mkModuleName name)
              allSelected selected = forM_ ["Tidepool.QQ.Bash","Tidepool.Command.Types","Tidepool.Data.Text"] $ \name ->
                unless (isJust (worldOriginalReferenceFor selected (actualOwner name)))
                  (fail ("Bash control lost its selected Original premise: " ++ name))
              check label context omitted replacements extra expression expected inspect =
                checkWithReceipt label context omitted replacements extra expression expected inspect (\_ _ -> pure ())
              checkWithReceipt = checkWithQualification Nothing []
              checkWithQualification reused producers label context omitted replacements extra expression expected inspect inspectReceipt = do
                hPutStrLn stderr ("Bash input control starting: " ++ label)
                let directory = rootB </> label
                createDirectory directory
                (inputPath,_) <- writeWorldCellAdmissionPacketEditingSources handles directory producer profile context
                  (effectsFiles ++ extra) omitted replacements
                selectedOwner <- newExactInputOwner
                selected <- readWorldInputsWithOwner selectedOwner inputPath
                inspect selected
                runScope (pure ()) $ \currentCompiler -> do
                  selectedReference <- scopedEnsureWorld currentCompiler
                    (ExactInputsRequest (worldInputsIdentity selected) (CompleteExactInputs inputPath)) >>= requireReady
                  hPutStrLn stderr ("Bash input control admitted: " ++ label)
                  -- These compiler-only invocations do not commit pending source
                  -- completions. Committed source reuse has its separate counted
                  -- CarriedType history; this pair checks repeated receipt identity.
                  let reusedCounter = "world.cell.reused_source_qualifications"
                      readCounter name = "exact_iface_read_calls." ++ name
                      hitCounter name = "exact_iface_decode_reuse." ++ name
                      -- Two requests, each with a declaration, two import
                      -- passes at most, and three overlapping producer closures.
                      decodes = concat [[(readCounter name,2),(hitCounter name,12)] | (name,_,_) <- producers]
                  (outcome,counters,diagnostics) <- captureDiagnosticsWithCounters ((reusedCounter,2):decodes) $ try $
                    forM_ (if expected == BashInputAccepted then [0,1 :: Int] else [0]) $ \iteration -> do
                      let caseLabel = "attempt-" ++ show iteration
                          qualify = case reused of
                            Nothing -> id
                            Just _ -> withFixtureEnvironment "TIDEPOOL_DISABLE_SOURCE_REUSE" (if iteration == 0 then "1" else "0")
                      qualify $ void $ compileDeclarationWith (\completed -> do
                        inspectReceipt selected completed
                        completion <- maybe (fail "Bash input check lost its World completion") pure
                          (completedCompilerWorldCompletion completed)
                        let sources = worldCellSources (worldCompilerCompletionInputs completion)
                        unless (WorldSources.sourceDomain sources == worldSourceDomainSha256 (worldInputsSources selected))
                          (fail "Bash input check changed its captured source domain")
                        forM_ recipeSources $ \(name,path) -> unless (path `elem` omitted) $ do
                          shipped <- maybe (fail ("missing shipped Bash source " ++ path)) pure
                            (lookup (BS8.pack path) libraryFiles)
                          case WorldSources.lookupModule sources name False of
                            WorldSources.Present source
                              | WorldSources.sourceRelative source == path
                              , WorldSources.sourceBytes source == shipped -> pure ()
                            _ -> fail ("Bash input check lost its captured HOME source " ++ name))
                        currentCompiler selected selectedReference directory template Nothing
                          caseLabel (401 + fromIntegral iteration) expression
                  let rejection required = filter (\entry -> all (`isInfixOf` entry) required) (lines diagnostics)
                      missingOriginal name = not (null (rejection
                        ["literal Bash expansion input","literal Bash expansion lacks its selected Original; owner=main:" ++ name]))
                  case (expected,outcome) of
                    (BashInputAccepted,Right ()) -> do
                      forM_ reused $ \count ->
                        unless (capturedDiagnosticCounterValues counters reusedCounter == Just [count])
                          (fail ("canonical selection did not reuse the expected qualification: "
                            ++ show (capturedDiagnosticCounterValues counters reusedCounter)))
                      forM_ producers $ \(name,expectedReads,minimumHits) -> do
                        let physical = capturedDiagnosticCounterValues counters (readCounter name)
                            shared = capturedDiagnosticCounterValues counters (hitCounter name)
                        unless (physical == Just expectedReads && maybe False ((>= minimumHits) . sum) shared)
                          (fail ("Bash producer decode counts differ in " ++ label
                            ++ ": " ++ show (name,physical,shared)))
                    (BashInputUnsupported,Left failure)
                      | (case fromException failure of
                          Just WorldCellUnsupported -> True
                          _ -> maybe False (any ((== "WorldCellUnsupported") . dMessage))
                            (sourceFailureDiagnostics failure))
                      , not (null (rejection ["world cell demand","unproved literal Bash quoter"])) -> pure ()
                    (BashInputNativeRefused name,Left failure)
                      | Just WorldCellUnsupported <- fromException failure
                      , missingOriginal name -> pure ()
                    (BashInputTypeRefused name,Left failure)
                      | Just WorldCellUnsupported <- fromException failure
                      , missingOriginal name -> pure ()
                    (BashInputSourceRefused name,Left failure)
                      | Just WorldCellUnavailable <- fromException failure
                      , sourceEvent:_ <- rejection ["world source import","ExecutionSourceChangedDuring"
                          ,"OriginalSourceBytesChanged",name] -> hPutStrLn stderr sourceEvent
                    (BashInputUnrootedRefused,Left failure)
                      | Just WorldCellCorrupt <- fromException failure
                      , "unauthorized source-less home import: main:Tidepool.Duration"
                          `isInfixOf` (diagnostics ++ show failure) -> pure ()
                    (_,Left failure) -> do
                      hPutStrLn stderr diagnostics
                      throwIO (failure :: SomeException)
                    (_,Right ()) -> fail ("Bash input control accepted its refused input: " ++ label)
                  hPutStrLn stderr ("Bash input control passed: " ++ label
                    ++ if expected == BashInputAccepted then " (first/repeated resident invocation)" else " (refused)")
          physicalReceipts <- newIORef Nothing
          -- These admissions have the same primary and captured sources.
          -- The carried facade pays for the first decode of each producer,
          -- then the direct import can share it on both resident invocations.
          let producerDecodes physical hits = [(name,physical,hits) | (name,_) <- recipeSources]
          checkWithQualification Nothing (producerDecodes [1] 1) "carried-and-captured" carried [] [] [] quoted BashInputAccepted allSelected
            (inspectRecipeReceipt physicalReceipts scope SelectedPhysicalRecipeReceipt)
          -- The carried facade is source-less. Reach the physical recipe in
          -- the driver's source graph so preparation must observe all three
          -- canonical producers as well as selecting their TYPE inputs.
          selectedRecipe <- lexical [directImport] parcel
          checkWithQualification Nothing (producerDecodes [] 4) "direct-selected-producers"
            selectedRecipe [] [] [] direct BashInputAccepted allSelected (\_ _ -> pure ())
          -- Ordinary exact selection deliberately omits one native owner;
          -- lexical/type closure cannot add it back. This capture is solely
          -- a negative control, not the positive publication's producer.
          negativeOriginal <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty CertifyHomeProductsCompile
            Nothing (rootA </> "CanonicalPartialFacadeAgain.hs") [rootA,libraryRoot,effectsRoot] Nothing
          negativeCapture <- capturePreparedFixture rootA negativeOriginal
          let nativeNames = capturedPreparedNames negativeCapture
          forM_ [("command","Tidepool.Command.Types"),("text","Tidepool.Data.Text")] $ \(short,name) -> do
            unless (name `elem` nativeNames) (fail "negative Bash capture lacks its genuine native owner")
            (_,negativeParcel) <- writeGenuineExecutionScopeWithContext (filter (/= name) nativeNames)
              [last facadeNames] rootA negativeCapture
            negativeLexical <- lexical [carriedLine] negativeParcel
            forM_ [("-sourceless",omittedLibrary),("-captured",[])] $ \(suffix,omitted) -> do
              check ("missing-native-" ++ short ++ suffix) negativeLexical omitted [] [] quoted (BashInputNativeRefused name) $ \selected ->
                unless (worldHasSelectedPrimary selected ("main",name)
                    && isNothing (worldOriginalReferenceFor selected (actualOwner name)))
                  (fail "ordinary exact Bash negative lost its TYPE-only premise")
              malformed <- omitBashTypePrimary rootB name carried
              check ("missing-type-" ++ short ++ suffix) malformed omitted [] [] quoted (BashInputTypeRefused name) $ \selected ->
                unless (not (worldHasSelectedPrimary selected ("main",name)))
                  (fail "malformed TYPE control retained the omitted primary owner")
          emptyPath <- issueCodecFixturePacket rootB "world-context-blocks.cbor" (encode
            (TList [TString "TPCODECFIXTURE1",TString "world-context-blocks",TList [TBytes producer]]))
          emptyParcel <- BS.readFile emptyPath >>= lexical [directImport]
          check "fresh-direct" emptyParcel [] [] [] direct BashInputAccepted $ \selected ->
            unless (not (any (\name -> worldHasSelectedPrimary selected ("main",name))
                ["Tidepool.QQ.Bash","Tidepool.Command.Types","Tidepool.Data.Text"]))
              (fail "fresh Bash control borrowed a selected recipe")
          (textScopePath,textParcel) <- writeGenuineExecutionScopeWithContext ["Tidepool.Data.Text"] [] rootA negativeCapture
          textScope <- readExactScope textScopePath >>= either fail pure
          mixedText <- lexical [directImport] textParcel
          physicalTextReceipts <- newIORef Nothing
          checkWithQualification (Just 1) [] "fresh-quoter-command-selected-text" mixedText [] [] [] direct BashInputAccepted (\selected ->
            unless (isJust (worldOriginalReferenceFor selected (actualOwner "Tidepool.Data.Text"))
                && not (worldHasSelectedPrimary selected ("main","Tidepool.QQ.Bash"))
                && not (worldHasSelectedPrimary selected ("main","Tidepool.Command.Types")))
              (fail "mixed fresh/selected Bash control lost its exact provenance premise"))
            (inspectRecipeReceipt physicalTextReceipts textScope FreshRecipePhysicalTextReceipt)
          textReceipts <- newIORef Nothing
          checkWithReceipt "fresh-quoter-command-selected-text-sourceless" mixedText ["Tidepool/Data/Text.hs"] [] [] direct
            BashInputAccepted (\selected -> do
              unless (isJust (worldOriginalReferenceFor selected (actualOwner "Tidepool.Data.Text"))
                  && not (worldHasSelectedPrimary selected ("main","Tidepool.QQ.Bash"))
                  && not (worldHasSelectedPrimary selected ("main","Tidepool.Command.Types")))
                (fail "source-less Text control lost its fresh/selected input premise")
              let sources = worldSourceRoots (worldInputsSources selected)
                  present path = any (Map.member path . worldSourceFiles) sources
              unless (not (present "Tidepool/Data/Text.hs")
                  && present "Tidepool/QQ/Bash.hs" && present "Tidepool/Command/Types.hs")
                (fail "source-less Text control changed its actual selective source omission"))
            (inspectRecipeReceipt textReceipts textScope FreshRecipeSourcelessTextReceipt)
          (_,textOnlyParcel) <- writeGenuineMetadataScopeWithContext ["Tidepool.Data.Text"] [] rootA negativeCapture
          mixedTextOnly <- lexical [directImport] textOnlyParcel
          check "fresh-quoter-command-text-interface-only" mixedTextOnly [] [] [] direct
            (BashInputNativeRefused "Tidepool.Data.Text") $ \selected ->
              unless (worldHasSelectedPrimary selected ("main","Tidepool.Data.Text")
                  && isNothing (worldOriginalReferenceFor selected (actualOwner "Tidepool.Data.Text"))
                  && not (worldHasSelectedPrimary selected ("main","Tidepool.QQ.Bash"))
                  && not (worldHasSelectedPrimary selected ("main","Tidepool.Command.Types")))
                (fail "mixed TYPE-only Text control lost its exact provenance premise")
          originalText <- maybe (fail "mixed Text drift control lacks its declared source") pure
            (lookup "Tidepool/Data/Text.hs" libraryFiles)
          check "fresh-quoter-command-selected-text-drift" mixedText []
            [("Tidepool/Data/Text.hs",originalText <> "\n-- changed selected Text source\n")] [] direct
            (BashInputSourceRefused "Tidepool.Data.Text") $ \selected ->
              unless (isJust (worldOriginalReferenceFor selected (actualOwner "Tidepool.Data.Text")))
                (fail "mixed Text drift control lost its selected Original")
          directCarried <- lexical [directImport] parcel
          freshParentContext <- lexical ["import FreshParent"] parcel
          let freshParentSource imports = BS8.unlines
                (["module FreshParent where"] ++ imports ++ ["freshParent :: Int","freshParent = 1"])
              parentUse = "freshParentUse = FreshParent.freshParent"
              childImport = "import Tidepool.Duration ()"
              parentImport = "import Tidepool.Effects.Core ()"
              selectedChild selected = unless
                (worldHasSelectedPrimary selected ("main","Tidepool.Duration")
                  && worldHasSelectedPrimary selected ("main","Tidepool.Effects.Core"))
                (fail "paired World source control lacks selected physical parent and source-less child")
          check "unrooted-physical-child" freshParentContext omittedLibrary []
            [("FreshParent.hs",freshParentSource [childImport])]
            parentUse BashInputUnrootedRefused selectedChild
          checkWithReceipt "reached-physical-child" freshParentContext omittedLibrary []
            [("FreshParent.hs",freshParentSource [parentImport,childImport])]
            parentUse BashInputAccepted selectedChild (\_ -> inspectParentReceipt scope)
          -- A verified declaration facade owns its export inventory without
          -- granting SOURCE access to its implementation TYPE requirements.
          (availabilityScopePath,availabilityParcel) <- writeGenuineExecutionScopeWithContext
            nativeNames [last facadeNames] rootA negativeCapture
          availabilityScope <- readExactScope availabilityScopePath >>= either fail pure
          let availabilityEnvironment = prHscEnv (pprPipelineResult negativeOriginal)
              facadeName = last facadeNames
          facadeHome <- maybe (fail "source-demand control lost its actual facade HMI") pure
            (lookupHpt (hsc_HPT availabilityEnvironment) (mkModuleName facadeName))
          facadeExports <- interfaceExports availabilityEnvironment (hm_iface facadeHome)
          facadeInterface <- worldFixtureTerm availabilityParcel >>= \term -> case term of
            TList [_,TBytes primary,_,_,TList blocks,_] -> do
              pairs <- forM blocks $ \block -> case block of
                TList [TBytes cid,TBytes body] -> pure (cid,body)
                _ -> fail "source-demand control lost a genuine Context block"
              worldFixturePrimaryInterface pairs primary ("main",facadeName)
            _ -> fail "source-demand control lost its genuine Context parcel"
          let surface = TList [TString "main",TString (T.pack facadeName),TBytes facadeInterface
                ,TBytes (encodeDeclarationExports facadeExports)]
          availableContext <- lexicalWithSurface surface ["import FreshParent"] availabilityParcel
          let availablePremise selected = do
                selectedChild selected
                withResidentCompilerScopes [] $ \scopes -> scopes (pure ()) $ \compiler -> scopedRunGhc compiler $ do
                  environment <- getSession
                  inputOwner <- liftIO (newExactInputOwner >>= newWorldInputReader)
                  admission <- liftIO (hydrateWorldDeclarationInputs inputOwner (PrivateDeclarationInputs emptyHydratedInterfaceClosure) environment selected)
                  case admission of
                    Right (_,_,[declaration]) -> do
                      let key entry = let artifact = worldTypeEntryArtifact entry in (exactUnit artifact,exactModule artifact)
                          available = Set.fromList (map key (verifiedWorldDeclarationTypeInputs declaration))
                      liftIO $ unless (all (`Set.member` available)
                          [("main","Tidepool.Effects.Core"),("main","Tidepool.Duration")])
                        (fail "source-demand control did not acquire the physical parent and child as declaration TYPE inputs")
                    _ -> liftIO (fail "source-demand control lacks its verified declaration facade")
          checkWithReceipt "already-type-newly-demanded-source" availableContext omittedLibrary []
            [("FreshParent.hs",freshParentSource [parentImport,childImport])]
            parentUse BashInputAccepted availablePremise (\_ -> inspectParentReceipt availabilityScope)
          originalCore <- maybe (fail "source-demand drift control lacks actual Effects.Core bytes") pure
            (lookup "Tidepool/Effects/Core.hs" effectsFiles)
          check "already-type-newly-demanded-source-drift" availableContext omittedLibrary
            [("Tidepool/Effects/Core.hs",originalCore <> "\n-- changed selected source\n")]
            [("FreshParent.hs",freshParentSource [parentImport,childImport])]
            parentUse (BashInputSourceRefused "Tidepool.Effects.Core") availablePremise
          -- Repeated logical spans and payloads leave only the probe's
          -- site identities to distinguish the two lexical scopes.
          let repeatedSites secondScope = unlines
                ["boundaryLiteral = ("
                ,"{-# LINE 91 \"Repeated.hs\" #-}"
                ,"  [bash|literal|], " ++ secondScope
                ,"{-# LINE 91 \"Repeated.hs\" #-}"
                ,"  [bash|literal|])"]
          check "repeated-quoter-sites" directCarried omittedLibrary [] []
            (repeatedSites "") BashInputAccepted allSelected
          check "repeated-shadowed-quoter" directCarried omittedLibrary [] []
            (repeatedSites "let bash = undefined in") BashInputUnsupported allSelected
          check "local-shadowed-quoter" directCarried omittedLibrary [] []
            "boundaryLiteral = let bash = undefined in [bash|literal|]" BashInputUnsupported allSelected
          foreignContext <- lexical [carriedLine,"import qualified Foreign"] parcel
          let foreignSource = BS8.unlines
                ["module Foreign (bash) where", "import Language.Haskell.TH.Quote (QuasiQuoter(..))"
                ,"bash :: QuasiQuoter", "bash = QuasiQuoter deny deny deny deny"
                ,"  where deny _ = fail \"foreign quoter must not execute\""]
          check "foreign-quoter" foreignContext omittedLibrary [] [("Foreign.hs",foreignSource)]
            "boundaryLiteral = [Foreign.bash|literal|]" BashInputUnsupported allSelected
          forM_ [("command","Tidepool/Command/Types.hs","Tidepool.Command.Types"),("text","Tidepool/Data/Text.hs","Tidepool.Data.Text")] $ \(short,path,name) -> do
            originalBytes <- maybe (fail "shadow control lacks its declared source") pure
              (lookup (BS8.pack path) libraryFiles)
            check ("shadowed-source-" ++ short) carried []
              [(BS8.pack path,originalBytes <> "\n-- changed captured source\n")] [] quoted (BashInputSourceRefused name) allSelected
  where
    requireReady (ExactInputsReady _ reference _) = pure reference
    requireReady other = fail ("carried-import fixture could not acquire its actual World: " ++ show other)
    compileDeclaration = compileDeclarationWith (const (pure ()))
    compileDeclarationWith inspect compiler facts reference root template operand label generation source = do
      let directory = root </> label
          recipe = WorldCellRecipe source template
      createDirectory directory
      planArgs <- decodeWorldArgs [WorldCellPlan (fixtureWorldPlan facts recipe (operandRequestIdentity <$> operand) (directory </> "plan.cbor"))]
      plan <- (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest planArgs) >=> finishCompletion) runBoundWorldCellPlan
      slots <- scopedRunGhc compiler $ do
        environment <- getSession
        parsed <- liftIO (analyzeOrderedCellWithFlags (hsc_dflags environment) template source)
          >>= either (liftIO . fail . show) pure
        liftIO $ forM (zip [0..] (cellPlanItems parsed)) $ \(ordinal,item) ->
          if sbKind (cellAnalysisVerdict item) == KDecl
            then pure (ordinal,if cellAnalysisPrologueOnly item
              then PlannedPrologue (generation+fromIntegral ordinal)
              else PlannedDeclaration (generation+fromIntegral ordinal))
            else fail "nominal TYPE probe unexpectedly contains an executable item"
      let question = WorldCellPrepareRequest (worldInputsIdentity facts) reference recipe operand plan
            (BS.replicate 32 23) generation slots directory (directory </> "prepared.cbor") [] []
      args <- decodeWorldArgs [WorldCellPrepare question]
      (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest args) >=> finishCompletion) $ \request -> do
        admitted <- boundWorldCellPreparation request >>= either throwIO pure
        _ <- scopedPrepareWorldCellStage compiler admitted >>= maybe (fail "carried-import declaration omitted its stage") pure
        completed <- scopedCompileWorldCell compiler admitted (PreparedProducts Nothing) Set.empty
        inspect completed
        pure completed

data CanonicalSetup
  = PhysicalCanonical Int (Maybe NativeDemandExchange)
  | CarriedCanonical NativeDemandExchange

-- The partial match embeds its defining source location in finalized Core.
-- The consuming World selects InterfaceOnly metadata, so new body demand must
-- use that exact Core owner. This is distinct from reusing issued native code.
worldCanonicalOriginalReuse :: IO ()
worldCanonicalOriginalReuse = withTiming $ withScratch $ \work ->
  bracket (newIORef []) (\owners -> readIORef owners >>= mapM_ hClose) $ \handles -> do
    let rootA = work </> "root-a"
        rootB = work </> "root-b"
        changedRoot = work </> "changed-source"
        names = ["CanonicalPartial", "CanonicalPartialConsumer"]
    mapM_ (createDirectoryIfMissing True) [rootA,rootB,changedRoot]
    -- GHC includes derived instance unfoldings in the family's ABI. Their
    -- generated partial-match locations must not depend on physical custody.
    coordinateSource <- BS.readFile "test-source-boot/fixtures/SourceCoordinateFamily.hs"
    dependentSource <- BS.readFile "test-source-boot/fixtures/SourceCoordinateDependent.hs"
    forM_ [rootA,rootB] $ \root -> do
      BS.writeFile (root </> "SourceCoordinateFamily.hs") coordinateSource
      BS.writeFile (root </> "SourceCoordinateDependent.hs") dependentSource
    let coordinateIdentity root = do
          compiled <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty CertifyHomeProductsCompile
            Nothing (root </> "SourceCoordinateDependent.hs") [root] Nothing
          coordinateFingerprints (prHscEnv (pprPipelineResult compiled))
    firstCoordinate <- coordinateIdentity rootA
    relocatedCoordinate <- coordinateIdentity rootB
    unless (firstCoordinate == relocatedCoordinate)
      (fail ("same selected source changed nominal family ABI after relocation: "
        ++ show firstCoordinate ++ " /= " ++ show relocatedCoordinate))
    let unrelatedRoot = work </> "unrelated-root"
    createDirectory unrelatedRoot
    prepended <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty CertifyHomeProductsCompile
      Nothing (rootA </> "SourceCoordinateDependent.hs") [unrelatedRoot,rootA] Nothing
    prependedCoordinate <- coordinateFingerprints (prHscEnv (pprPipelineResult prepended))
    unless (prependedCoordinate == firstCoordinate)
      (fail "an unrelated preceding source root changed the selected family ABI")
    BS.writeFile (rootB </> "SourceCoordinateFamily.hs")
      (BS8.pack (replaceText "Number Int" "Number Integer" (BS8.unpack coordinateSource)))
    changedCoordinate <- coordinateIdentity rootB
    unless (fst changedCoordinate /= fst firstCoordinate && snd changedCoordinate /= snd firstCoordinate)
      (fail "a real field type change lost its distinct compiler-issued family ABI")
    BS.writeFile (rootB </> "SourceCoordinateFamily.hs") coordinateSource
    coordinateSourceControls work rootA coordinateSource
    sources <- forM names $ \name -> do
      let relative = name ++ ".hs"
      bytes <- BS.readFile ("test-source-boot/fixtures" </> relative)
      BS.writeFile (rootA </> relative) bytes
      pure (BS8.pack relative,bytes)
    original <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty CertifyHomeProductsCompile
      Nothing (rootA </> "CanonicalPartialConsumer.hs") [rootA] Nothing
    fixture <- capturePreparedFixture rootA original
    (scopePath,nativeParcel) <- writeGenuineExecutionScopeWithContext names names rootA fixture
    scope <- readExactScope scopePath >>= either fail pure
    (metadataScopePath,contextParcel) <- writeGenuineMetadataScopeWithContext names names rootA fixture
    metadataScope <- readExactScope metadataScopePath >>= either fail pure
    unless (null (scopeProducts metadataScope)
        && Set.fromList [exactModule artifact | (artifact,_,_) <- scopeInterfaces metadataScope]
          == Set.fromList names)
      (fail "InterfaceOnly fixture accidentally selected a native Original or lost metadata")
    proof <- maybe (fail "canonical partial fixture lacks its issued proof") pure
      (Map.lookup ("main","CanonicalPartial") (scopeModuleInterfaceProofs scope))
    core <- maybe (fail "canonical partial fixture lacks defining Core") pure (canonicalCoreArtifact proof)
    coreBytes <- BS.readFile (canonicalCorePath core)
    unless ("main/CanonicalPartial.hs" `BS.isInfixOf` coreBytes)
      (fail "partial-match fixture did not retain its issued logical source location")
    expected <- fmap (Map.unionsWith (++)) $ forM (scopeProducts scope) $ \product' ->
      if originalModule product' `elem` names then nativeRows names (originalProductPath product')
      else pure Map.empty
    unless (Map.keysSet expected == Set.fromList names)
      (fail "root-A fixture did not issue both canonical native products")
    producer <- rawWorldHex (scopeProducerSha256 scope)
    profile <- rootedProfileIdentity >>= rawWorldHex
    let bridgeSource = BS8.unlines
          ["{-# LANGUAGE TypeFamilies #-}","module FreshCanonicalBridge where"
          ,"import qualified CanonicalPartialConsumer", "import qualified CanonicalPartial"
          ,"semantic :: Int"
          ,"semantic = CanonicalPartial.canonicalMethod (CanonicalPartial.familyValue :: CanonicalPartial.CanonicalFamily Int)"
          ,"bridge :: Int -> Int", "bridge 7 = CanonicalPartialConsumer.usePartial 7 + field Empty + missing (0 :: Int) + authored 2 + semantic"
          ,"data Record = Record { field :: Int } | Empty"
          ,"class Missing a where missing :: a -> Int", "instance Missing Int"
          ,"{-# LINE 91 \"Authored.hs\" #-}","{-# NOINLINE authored #-}","authored :: Int -> Int", "authored 2 = 3"]
    -- Ordinary GHC independently checks the fresh class/family/value importer.
    -- The held-World path below must compile it against retained canonical Names.
    BS.writeFile (rootA </> "FreshCanonicalBridge.hs") bridgeSource
    createDirectoryIfMissing True (work </> "oracle")
    (oracleExit,oracleValue,oracleErrors) <- readProcessWithExitCode "ghc"
      ["-v0","-ignore-dot-ghci","-outputdir",work </> "oracle","-i" ++ rootA
      ,rootA </> "FreshCanonicalBridge.hs","-e","FreshCanonicalBridge.semantic"] ""
    unless (oracleExit == ExitSuccess && words oracleValue == ["42"])
      (fail ("fresh canonical importer GHC oracle failed: " ++ oracleValue ++ oracleErrors))
    let admittedSources = ("SourceCoordinateFamily.hs",coordinateSource):("SourceCoordinateDependent.hs",dependentSource)
          :("FreshCanonicalBridge.hs",bridgeSource):("Obstructed.hs/Child.hs","module Child where")
          :("SignatureOnly.hsig","signature SignatureOnly where"):sources
    (packetPath,_) <- writeWorldCellAdmissionPacketWithSources handles rootB producer profile contextParcel admittedSources
    owner <- newExactInputOwner
    facts <- readWorldInputsWithOwner owner packetPath
    let identity = worldInputsIdentity facts
    -- A second binding scope has independent World identity and no successor
    -- link. Its captured sources and issued canonical versions are identical.
    siblingPacket <- decode =<< BS.readFile packetPath
    let siblingWorld scope = do
          let siblingPath = rootB </> ("sibling-" ++ show scope ++ ".cbor")
          case siblingPacket of
            TList [tag,version,TBytes receipt,source,toolchain,packages,rows,acquisition,TBytes visibility,primary,blocks] -> do
              restoration <- decode receipt
              bindings <- decode visibility
              case (restoration,bindings) of
                (TList fields,TList [TString "TPCWBIND4",TInt 0,bindingRoot]) | length fields == 10 -> do
                  let scoped = TList (take 6 fields ++ [TInt scope] ++ drop 7 fields)
                      visible = TList [TString "TPCWBIND4",TInt scope,bindingRoot]
                  BS.writeFile siblingPath $ encode $ TList
                    [tag,version,TBytes (encode scoped),source,toolchain,packages,rows,acquisition
                    ,TBytes (encode visible),primary,blocks]
                _ -> fail "canonical sibling needs an empty initial binding scope"
            _ -> fail "canonical sibling needs its complete World packet"
          siblingFacts <- readWorldInputsWithOwner owner siblingPath
          let siblingIdentity = worldInputsIdentity siblingFacts
          unless (siblingIdentity /= identity && worldInputsBindingScope siblingFacts == fromIntegral scope)
            (fail "canonical sibling did not select a distinct binding scope")
          pure (siblingIdentity,siblingPath)
    (siblingIdentity,siblingPath) <- siblingWorld 1
    pending <- mapM siblingWorld [2,3,4]
    (partialIdentity,partialPath) <- siblingWorld 5
    rooted <- canonicalizePath rootB
    withRootedCompilerEnvironment rooted $ do
      let checkPartial = do
            -- Keep the issued TYPE/Core owner and all prior native groups except
            -- usePartial. The missing body itself depends on a held private relay.
            let ownerName = "CanonicalPartialConsumer"
                binder symbol = TList [TString (symbolNamespace symbol),TString (symbolOccurrence symbol)
                  ,maybe TNull TString (symbolRecordParent symbol)]
                held = [(originalOrdinal group,originalBinders group)
                  | available <- scopeAvailableOriginalProducts scope, originalModule available == T.unpack ownerName
                  , group <- originalGroups available, all ((/= "usePartial") . symbolOccurrence) (originalBinders group)]
                records = TList [TList [TInt (fromIntegral ordinal),TList (map binder binders)] | (ordinal,binders) <- sortOn fst held]
                imports = ["import qualified CanonicalPartialConsumer"]
            TList [context,TBytes primary,rows,durable,TList blocks,TBytes lexical] <- decode nativeParcel
            let pairs = [(a,b) | TList [TBytes a,TBytes b] <- blocks]
            indexed <- worldFixtureHamtRows pairs primary
            [cid] <- fmap concat $ forM indexed $ \(key,reference) -> do
              name <- worldFixtureField "module" key
              if name == TString ownerName then (:[]) <$> worldFixtureLink reference else pure []
            TList [TString "TPCWPRIMARY3",TList [TInt 1,iface,originalBinding],semantics] <- worldFixtureBlock pairs cid
            let modified = TList [TString "TPCWPRIMARY3",TList [TInt 2,iface,originalBinding,records],semantics]
            ([next,unchanged],changed) <- rewriteWorldFixtureBlock cid modified [primary,lexical] pairs
            let surface = encode (TList [TString "TPCWLEX2",TList (map (TString . T.pack) imports),TNull,TNull])
            surfaceCid <- worldFixtureCID surface
            let checkDirect label setup selectedSources membership selectedLexical = do
                  let directory = work </> label
                      parcel = encode (TList [context,TBytes next,rows,durable,TList
                        [TList [TBytes key,TBytes body] | (key,body) <- membership],TBytes selectedLexical])
                  createDirectory directory
                  (path,_) <- writeWorldCellAdmissionPacketWithSources handles directory producer profile parcel selectedSources
                  publisher <- newExactInputOwner
                  selectedFacts <- readWorldInputsWithOwner publisher path
                  let world = worldInputsIdentity selectedFacts
                      binding (artifact,selection) = TList [TBytes artifact,TBytes selection]
                      respond denyRelay query = do
                        TList [TString "TPDEPENDENCYQUERY1",TInt origin,TList uses] <- pure query
                        occurrences <- forM uses $ \case
                          TList [TString "main",TString name,interface,native,TList [TString "main",TString owner,_,TString occurrence,_]] -> do
                            Just ref <- pure (worldOriginalReferenceFor selectedFacts (mkModule (stringToUnit "main") (mkModuleName (T.unpack name))))
                            let (actualInterface,actualNative) = worldOriginalReferenceBindings ref
                            unless (name == owner && interface == binding actualInterface && native == binding actualNative)
                              (fail "direct Original demand used a different owner or selection")
                            pure (name,occurrence)
                          _ -> fail "direct Original demand lost its defining coordinates"
                        let response
                              | denyRelay && (ownerName,"relay") `elem` occurrences = NativeRefused $
                                  encode (TList [TString "TPNATIVEREFUSAL1",TInt 2,TString "held relay withheld"])
                              | otherwise = NativeResolved $ encode (TList [TString "TPDEPENDENCYREPLY1",TInt origin,TList
                                  [TList [coordinate,TList [],TList []] | coordinate <- uses]])
                        pure (response,[(origin,name,occurrence) | (name,occurrence) <- occurrences])
                  withQuietStdout $ withResidentCompilerScopes [] $ \runScope -> runScope (pure ()) $ \compiler -> do
                    reference <- scopedEnsureWorld compiler (ExactInputsRequest world (CompleteExactInputs path)) >>= requireReady
                    let run generation which expression denyRelay =
                          withWorldDependencyPeer selectedFacts (BS.replicate 32 29) (respond denyRelay) $ \native ->
                            issueCanonicalWith (setup native) compiler world reference (directory </> which)
                              generation imports ("let answer = " ++ expression) [(0,PlannedBind generation)] $ \issued -> do
                                products <- readUnofferedWorldProducts (issued </> "stage-0")
                                let support = [(mode,row) | (mode,_,row@(TList [_,TString name,_,_])) <- products
                                      , T.unpack name `elem` names]
                                unless (all ((== SelectedWorldGroups) . fst) support)
                                  (fail "partial Original extension widened to a complete product")
                                selectedRows names (map snd support)
                        mixed = "CanonicalPartialConsumer.independent 5 (CanonicalPartialConsumer.usePartial 7)"
                        old = [(0,ownerName,"independent"),(1,ownerName,"independent")]
                    (Right inherited,seen) <- run 211 "held" "CanonicalPartialConsumer.independent 5 9" False
                    unless (Map.null inherited && sort (concat seen) == old)
                      (fail "existing direct Original was re-prepared or lost native demand")
                    (issued,queries) <- run 212 "mixed" mixed False
                    requireProducts (Map.restrictKeys expected (Set.singleton (T.unpack ownerName))) issued
                    unless (sort (concat queries) == sort ((1,ownerName,"relay"):(1,"CanonicalPartial","partial"):old)
                        && case issued of
                          Right additions -> case Map.elems additions of
                            [[TList [_,_,_,TList [_]]]] -> True
                            _ -> False
                          _ -> False)
                      (fail "mixed demand substituted a prior binder or reissued held groups")
                    try (run 213 "withheld" mixed True) >>= \case
                      Left (NativeDemandRejected _ "held relay withheld") -> pure ()
                      Left other -> fail ("private relay refusal lost its cause: " ++ show other)
                      Right _ -> fail "held private binder was silently rebuilt after refusal"
            checkDirect "direct-physical" (PhysicalCanonical 2 . Just) admittedSources changed unchanged
            checkDirect "direct-carried" CarriedCanonical [] ((surfaceCid,surface):changed) surfaceCid
      checkPartial
      -- The packet keeps the same genuine A proof while changing only source
      -- bytes. A new source-domain identity does not endorse that old proof.
      let changedSources = [(name,if name == "CanonicalPartial.hs" then bytes <> "\n-- changed\n" else bytes)
            | (name,bytes) <- sources]
      (changedPacket,_) <- writeWorldCellAdmissionPacketWithSources handles changedRoot producer profile contextParcel
        (("FreshCanonicalBridge.hs",bridgeSource):changedSources)
      changedOwner <- newExactInputOwner
      changedFacts <- readWorldInputsWithOwner changedOwner changedPacket
      let changedIdentity = worldInputsIdentity changedFacts
      unless (changedIdentity /= identity) (fail "changed source fixture did not change the actual World identity")
      let scanned = "world.cell.sibling_tickets_examined"
          donorRank name = "world.cell.sibling_donor_rank.main:" ++ name
      -- One universe retains the actual native body cache across Worlds.
      firstIdentity <- withQuietStdout $ withResidentCompilerScopes [] $ \runScope -> do
        let typeOnlyCounters = ["world.cell.canonical_body_acquisitions","world.cell.canonical_body_cache_hits"
              ,"world.cell.canonical_make_view_core_reads","world.cell.canonical_make_view_core_bytes"
              ,"finalized_core_admitted_seeds","finalized_core_encoding_attempts"]
            frontendCounters = [("world.cell.source_frontends.main:" ++ name,1) | name <- names]
            -- These fixed-cohort native counters have a 64-row observation
            -- allowance; overflow refuses evidence rather than implying reuse.
            parsedHeader = "world.cell.source_headers_parsed.main:FreshCanonicalBridge"
            reusedHeader = "world.cell.source_headers_reused.main:FreshCanonicalBridge"
            reusedGraph = "world.cell.committed_driver_reused_modules"
            encodings = "finalized_package_encoding_attempts"
            captures = "finalized_module_capture_reuses"
            packageCounters = [(name,512) | name <- ["package_preflight.root_requests"
              ,"package_preflight.physical_reads","package_source.reused","package_source.acquired"
              ,"package_source.unqualified"]]
            nativeCounters = (scanned,64) : frontendCounters ++ packageCounters ++ [(encodings,64),(captures,64),("world.cell.source_frontends.main:FreshCanonicalBridge",32)
              ,(reusedGraph,32),(parsedHeader,32),(reusedHeader,32)
              ,("finalized_core_admitted_seeds",64)
              ,("world.cell.canonical_body_cache_hits",64),("original_prepared_cache_hits",64)]
        firstInterface <- runScope (pure ()) $ \compiler -> do
          (reference,queryEvidence,_) <- captureDiagnosticsWithCounters [(name,1) | name <- typeOnlyCounters] $ do
            ready <- scopedEnsureWorld compiler (ExactInputsRequest identity (CompleteExactInputs packetPath))
            reference <- requireReady ready
            let inspection = StructuredInspection (StructuredPublicModule "CanonicalPartialConsumer")
                  StructuredValueName "usePartial" (InspectionProvenance 1 "canonical-root-relocation")
                question = WorldQueryRequest identity reference
                  (WorldPublicModuleQuery (WorldPublicType inspection)) (rootB </> "type-answer.bin")
            args <- decodeWorldArgs [WorldQuery question]
            answer <- (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest args) >=> finishCompletion) runBoundWorldQuery
            unless (BS.take 8 answer == "TPWQ0002") (fail "World type query lost its response framing")
            case deserialiseFromBytes decodeTerm (BL.fromStrict (BS.drop 12 answer)) of
              Right (remaining,TList [_,TBytes actual,TInt 1,TString "CanonicalPartialConsumer",_
                ,TList [TString "resolved",TString "main",TString "CanonicalPartialConsumer",_],_,TBytes payload])
                | BL.null remaining,actual == worldInputsIdentityBytes facts,"Int" `BS.isInfixOf` payload -> pure ()
              _ -> fail "real World query did not resolve the canonical value's type"
            pure reference
          forM_ typeOnlyCounters $ \counter -> do
            values <- observed queryEvidence counter
            unless (sum values == 0)
              (fail ("TYPE-only World query acquired or encoded native Core: " ++ counter))
          forM_ [("Obstructed",1),("SignatureOnly",0)] $ \(owner,reason) -> do
            let inspection = StructuredInspection (StructuredPublicModule owner)
                  StructuredValueName "value" (InspectionProvenance 1 "captured-public-search")
                question = WorldQueryRequest identity reference
                  (WorldPublicModuleQuery (WorldPublicType inspection)) (rootB </> owner ++ ".answer")
            args <- decodeWorldArgs [WorldQuery question]
            answer <- (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest args) >=> finishCompletion) runBoundWorldQuery
            case deserialiseFromBytes decodeTerm (BL.fromStrict (BS.drop 12 answer)) of
              Right (remaining,TList [_,TBytes actual,TInt 1,_,_,TList [TString "rejected",TInt code],_,_])
                | BL.null remaining,actual == worldInputsIdentityBytes facts,code == reason -> pure ()
              _ -> fail ("public inspection treated a blocked source as absent: " ++ owner)
          worldCoordinateIdentity Nothing firstCoordinate compiler facts reference rootB
          (first,firstEvidence,firstDiagnostics) <- captureDiagnosticsWithCounters nativeCounters
            (prepare compiler identity reference rootB "native-first" 81)
          requireProducts expected first `onException` hPutStrLn stderr firstDiagnostics
          firstSeeds <- observed firstEvidence "finalized_core_admitted_seeds"
          unless (sum firstSeeds > 0)
            (fail "first native World request did not decode the issued canonical body")
          (warm,warmEvidence,warmDiagnostics) <- captureDiagnosticsWithCounters nativeCounters
            (prepare compiler identity reference rootB "native-warm" 91)
          requireProducts expected warm `onException` hPutStrLn stderr warmDiagnostics
          -- Every import must still select its current owner. A repeated
          -- request on this rooted boot needs no installed-file observations.
          let total counter = sum <$> observed warmEvidence counter
          requests <- total "package_preflight.root_requests"
          hits <- total "package_source.reused"
          reads <- total "package_preflight.physical_reads"
          acquired <- total "package_source.acquired"
          unqualified <- total "package_source.unqualified"
          unless (requests > 0 && hits >= requests && reads + acquired + unqualified == 0)
            (fail ("repeated World package witness work (requests,hits,reads,acquired,unqualified): "
               ++ show (requests,hits,reads,acquired,unqualified)))
          bodyHits <- observed warmEvidence "world.cell.canonical_body_cache_hits"
          preparedHits <- observed warmEvidence "original_prepared_cache_hits"
          warmSeeds <- observed warmEvidence "finalized_core_admitted_seeds"
          unless (sum bodyHits + sum preparedHits > 0 && sum warmSeeds == 0)
            (fail "repeated native World request did not reuse its decoded canonical body")
          warmScans <- observed warmEvidence scanned
          unless (null warmScans)
            (fail ("local canonical hits searched other Worlds: " ++ show warmScans))
          firstEncodings <- observed firstEvidence encodings
          warmEncodings <- observed warmEvidence encodings
          firstCaptures <- observed firstEvidence captures
          warmCaptures <- observed warmEvidence captures
          hPutStrLn stderr ("World finalized package encodings and reused captures (first, warm) "
            ++ show ((sum firstEncodings,sum firstCaptures),(sum warmEncodings,sum warmCaptures)))
          unless (sum warmEncodings < sum firstEncodings && sum warmCaptures > sum firstCaptures
              && sum warmEncodings + sum warmCaptures == sum firstEncodings + sum firstCaptures)
            (fail "warm World did not replace package encodings with matched completed captures")
          noSelectedFrontends names firstEvidence
          noSelectedFrontends names warmEvidence
          firstBridge <- observed firstEvidence "world.cell.source_frontends.main:FreshCanonicalBridge"
          warmBridge <- observed warmEvidence "world.cell.source_frontends.main:FreshCanonicalBridge"
          firstHeaders <- observed firstEvidence parsedHeader
          warmHeaders <- observed warmEvidence parsedHeader
          warmReuses <- observed warmEvidence reusedHeader
          warmGraphs <- observed warmEvidence reusedGraph
          firstIdentity <- freshInterface first
          warmIdentity <- freshInterface warm
          unless (warmIdentity == firstIdentity)
            (fail "captured header reuse changed the fresh importer interface")
          unless (firstHeaders == [1] && null warmHeaders && null warmReuses && warmGraphs == [toInteger (1 + length names)])
            (fail ("generated targets did not borrow the full graph without replaying headers: "
              ++ show (firstHeaders,warmHeaders,warmReuses,warmGraphs)))
          unless (sum firstBridge == 1 && sum warmBridge == 0)
            (fail "canonical dependency replayed its completed source importer across stages or requests")
          (sequential,_,sequentialDiagnostics) <- captureDiagnosticsWithCounters nativeCounters
            (prepareWith True compiler identity reference rootB "native-sequential" 121)
          requireProducts expected sequential `onException` hPutStrLn stderr sequentialDiagnostics
          pure firstIdentity
        -- Other agents can finish planning before this sibling prepares.
        -- These newer realizations own no committed canonical products.
        forM_ pending $ \(waiting,path) -> runScope (pure ()) $ \compiler -> do
          _ <- scopedEnsureWorld compiler (ExactInputsRequest waiting (CompleteExactInputs path))
            >>= requireReady
          root <- rawWorldHex waiting
          let recipe = WorldCellRecipe "let pending = True" ""
              planRequest = WorldCellPlanRequest root (WorldCellSyntax [] Nothing) recipe Nothing (path ++ ".plan")
          args <- decodeWorldArgs [WorldCellPlan planRequest]
          _ <- (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest args) >=> finishCompletion) runBoundWorldCellPlan
          pure ()
        -- A newer committed sibling can donate CanonicalPartial but has
        -- never compiled CanonicalPartialConsumer. Each demand must find
        -- its own body, including when later plans have no products.
        runScope (pure ()) $ \compiler -> do
          reference <- scopedEnsureWorld compiler (ExactInputsRequest partialIdentity (CompleteExactInputs partialPath))
            >>= requireReady
          let roots = "world.cell.canonical_recovery_roots"
          (partial,evidence,diagnostics) <- captureDiagnosticsWithCounters [(roots,4)] $
            issueCanonicalWith (PhysicalCanonical 1 Nothing) compiler partialIdentity reference (rootB </> "native-partial") 126
              ["import qualified CanonicalPartial"] "answer :: Int\nanswer = CanonicalPartial.partial (Just 7)"
              [(0,PlannedDeclaration 126)] (const (pure ()))
          either (fail . show) pure partial `onException` hPutStrLn stderr diagnostics
          retained <- observed evidence roots
          unless (retained == [1]) (fail ("unexpected partial donor roots: " ++ show retained))
        runScope (pure ()) $ \compiler -> do
          siblingRef <- scopedEnsureWorld compiler (ExactInputsRequest siblingIdentity (CompleteExactInputs siblingPath))
            >>= requireReady
          (sibling,evidence,diagnostics) <- captureDiagnosticsWithCounters
            ([(donorRank name,64) | name <- names] ++
             [("world.cell.sibling_canonical_bodies",64),("world.cell.sibling_projection_offers",64)
              ,("original_rebound_group_hits",64)] ++ nativeCounters)
            (prepare compiler siblingIdentity siblingRef rootB "native-sibling" 131)
          requireProducts expected sibling `onException` hPutStrLn stderr diagnostics
          examined <- observed evidence scanned
          newest <- observed evidence (donorRank "CanonicalPartial")
          oldest <- observed evidence (donorRank "CanonicalPartialConsumer")
          -- Each borrowed component reports its donor. The newer sibling
          -- supplies partial, the oldest supplies usePartial and relay.
          -- Three intervening plans contribute to ranks, never to coverage.
          unless (examined == [5] && newest == [1] && oldest == [5,5])
            (fail ("canonical recovery used the wrong donors: " ++ show (examined,newest,oldest)))
          borrowed <- observed evidence "world.cell.sibling_canonical_bodies"
          offered <- observed evidence "world.cell.sibling_projection_offers"
          rawHits <- observed evidence "original_rebound_group_hits"
          unless (sum offered > 0 && sum rawHits > 0)
            (fail ("canonical sibling missed compatible projected groups: " ++ show (offered,rawHits)))
          decoded <- observed evidence "finalized_core_admitted_seeds"
          fresh <- observed evidence "world.cell.source_frontends.main:FreshCanonicalBridge"
          siblingHeaders <- observed evidence parsedHeader
          unless (siblingHeaders == [1])
            (fail "an independent materialization did not parse its own dependency header")
          unless (sum borrowed > 0 && sum decoded == 0 && sum fresh == 1)
            (fail ("independent World reused private source or missed canonical bodies: "
              ++ show (borrowed,decoded,fresh)))
          noSelectedFrontends names evidence
          siblingInterface <- freshInterface sibling
          unless (firstInterface == siblingInterface)
            (fail "sibling recovery changed the fresh importer interface")
        runScope (pure ()) $ \compiler -> do
          -- A committed donor cannot override current source qualification.
          changedReady <- scopedEnsureWorld compiler (ExactInputsRequest changedIdentity (CompleteExactInputs changedPacket))
          changedReference <- requireReady changedReady
          (refused,changedDiagnostics) <- captureDiagnostics
            (prepare compiler changedIdentity changedReference changedRoot "native-refused" 111)
          (case refused of
            Left WorldCellUnavailable | "OriginalSourceBytesChanged" `isInfixOf` changedDiagnostics
              && "CanonicalPartial" `isInfixOf` changedDiagnostics -> pure ()
            _ -> fail "changed captured source did not refuse the unchanged canonical proof")
            `onException` hPutStrLn stderr changedDiagnostics
        pure firstInterface
      -- A distinct universe has no body cache or previous HPT to lend this request.
      withQuietStdout $ withResidentCompilerScopes [] $ \runScope -> runScope (pure ()) $ \compiler -> do
        ready <- scopedEnsureWorld compiler (ExactInputsRequest identity (CompleteExactInputs packetPath))
        reference <- requireReady ready
        let coldCounters = [("world.cell.source_frontends.main:" ++ name,1) | name <- names]
              ++ [("package_source.acquired",512),(scanned,64),("world.cell.sibling_canonical_bodies",64),("finalized_core_admitted_seeds",64)]
        (cold,coldEvidence,coldDiagnostics) <- captureDiagnosticsWithCounters coldCounters
          (prepare compiler identity reference rootB "native-cold" 101)
        requireProducts expected cold `onException` hPutStrLn stderr coldDiagnostics
        coldIdentity <- freshInterface cold
        unless (firstIdentity == coldIdentity)
          (fail "identical captured sources changed interface across independent World materializations")
        coldPackages <- observed coldEvidence "package_source.acquired"
        unless (sum coldPackages > 0)
          (fail "independent rooted boot inherited an earlier universe's package observations")
        coldScans <- observed coldEvidence scanned
        coldDonations <- observed coldEvidence "world.cell.sibling_canonical_bodies"
        unless (coldScans == [0] && null coldDonations)
          (fail ("restarted compiler retained canonical donors: " ++ show (coldScans,coldDonations)))
        coldSeeds <- observed coldEvidence "finalized_core_admitted_seeds"
        unless (sum coldSeeds > 0)
          (fail "cold native World request did not decode its retained canonical Core")
        noSelectedFrontends names coldEvidence
      -- A declaration can require the entire canonical graph before the
      -- driver's imports are qualified. Its TYPE knot must be reusable too.
      let declared = "CanonicalPartialConsumer"
          originalEnv = prHscEnv (pprPipelineResult original)
          declarationRoot = work </> "declared"
      createDirectory declarationRoot
      declaredHome <- maybe (fail "missing declaration HOME") pure
        (lookupHpt (hsc_HPT originalEnv) (mkModuleName declared))
      declaredExports <- interfaceExports originalEnv (hm_iface declaredHome)
      declarationParcel <- decode contextParcel >>= \case
        TList [context,TBytes primary,rows,durable,TList blocks,_] -> do
          pairs <- forM blocks $ \case
            TList [TBytes cid,TBytes body] -> pure (cid,body)
            _ -> fail "missing canonical declaration block"
          seal <- worldFixturePrimaryInterface pairs primary ("main",declared)
          let surface = TList [TString "main",TString (T.pack declared),TBytes seal
                ,TBytes (encodeDeclarationExports declaredExports)]
              body = encode (TList [TString "TPCWLEX2",TList [],surface,TNull])
          cid <- worldFixtureCID body
          pure (encode (TList [context,TBytes primary,rows,durable
            ,TList (TList [TBytes cid,TBytes body]:blocks),TBytes cid]))
        _ -> fail "missing canonical declaration parcel"
      (declarationPath,_) <- writeWorldCellAdmissionPacketWithSources handles declarationRoot producer profile declarationParcel admittedSources
      declarationIdentity <- worldInputsIdentity <$> readWorldInputsWithOwner owner declarationPath
      withQuietStdout $ withResidentCompilerScopes [] $ \runScope -> runScope (pure ()) $ \compiler -> do
        reference <- scopedEnsureWorld compiler (ExactInputsRequest declarationIdentity (CompleteExactInputs declarationPath))
          >>= requireReady
        let run label generation = do
              let homes = "world.cell.committed_qualification_homes"
                  rebuilt = "exact_scope.typechecked_interfaces"
              (result,evidence,diagnostics) <- captureDiagnosticsWithCounters [(homes,4),(rebuilt,8)] $
                prepareSlice compiler declarationIdentity reference rootB label generation "CanonicalPartialConsumer.usePartial 7"
              requireProducts expected result `onException` hPutStrLn stderr diagnostics
              (,,) <$> either (fail . show) pure result <*> observed evidence homes <*> observed evidence rebuilt
        (first,initial,cold) <- run "declared-cold" 136
        (second,borrowed,warm) <- run "declared-warm" 137
        let count = toInteger (length names)
        unless (first == second && null initial && borrowed == [count] && cold == [count] && null warm)
          (fail ("declaration repeated the canonical TYPE knot: " ++ show (initial,borrowed,cold,warm)))
      -- Two Worlds cover disjoint components of one original. The first
      -- donor with a matching version cannot answer every demand by itself.
      withQuietStdout $ withResidentCompilerScopes [] $ \runScope -> do
        let consumer = "CanonicalPartialConsumer"
            prepareIn world path perform = runScope (pure ()) $ \compiler -> do
              reference <- scopedEnsureWorld compiler (ExactInputsRequest world (CompleteExactInputs path))
                >>= requireReady
              perform compiler reference
            narrow = "CanonicalPartialConsumer.usePartial 7"
            wide = "CanonicalPartialConsumer.independent 5 (" ++ narrow ++ ")"
            lowered = "original_home_prepared_core_groups"
        prepareIn identity packetPath $ \compiler reference -> do
          rows <- prepareSlice compiler identity reference rootB "disjoint-first" 181 narrow
          requireProducts expected rows
        prepareIn partialIdentity partialPath $ \compiler reference -> do
          rows <- issueCanonical compiler partialIdentity reference (rootB </> "disjoint-second") 182
            ["import qualified CanonicalPartialConsumer"] "let answer = CanonicalPartialConsumer.independent 5 7"
            [(0,PlannedBind 182)] $ \directory -> do
              products <- readUnofferedWorldProducts (directory </> "stage-0")
              pure [(coverage,groups)
                | (coverage,_,TList [TString "main",TString name,_,TList groups]) <- products
                , name == T.pack consumer]
          case rows of
            Right [(SelectedWorldGroups,[group])] | defines consumer "independent" group -> pure ()
            _ -> fail "second World must publish only the disjoint helper"
        prepareIn siblingIdentity siblingPath $ \compiler reference -> do
          let acquire label generation ranks scans = do
                let counters = [lowered,scanned,donorRank consumer]
                (result,evidence,diagnostics) <- captureDiagnosticsWithCounters [(key,8) | key <- counters] $
                  prepareSlice compiler siblingIdentity reference rootB label generation wide
                requireProducts expected result `onException` hPutStrLn stderr diagnostics
                work <- observed evidence lowered
                tickets <- observed evidence scanned
                borrowed <- sort <$> observed evidence (donorRank consumer)
                unless (null work && tickets == scans && borrowed == ranks)
                  (fail (label ++ " missed disjoint HOME coverage: " ++ show (work,tickets,borrowed)))
                either (fail . show) pure result
          joined <- acquire "disjoint-joined" 183 [1,2,2] [2]
          repeated <- acquire "disjoint-repeated" 184 [] []
          unless (joined == repeated) (fail "local warm products changed after joining disjoint donors")
      -- Start without any complete projection. The sibling must reissue
      -- checked groups from a partial donor under its own resolver. Reserve
      -- exactly two independent Worlds so a third admission evicts the donor.
      let nativeRoot = work </> "native-primary"
      createDirectory nativeRoot
      (nativePath,_) <- writeWorldCellAdmissionPacketWithSources handles nativeRoot producer profile nativeParcel admittedSources
      nativeFacts <- readWorldInputsWithOwner owner nativePath
      unless (worldSourceDomainSha256 (worldInputsSources nativeFacts) == worldSourceDomainSha256 (worldInputsSources facts)
          && not (worldInputsSamePrimary facts nativeFacts))
        (fail "native control requires the same source domain and a different selected primary")
      let nativeIdentity = worldInputsIdentity nativeFacts
          charge = fst . worldInputsRetainedCharge
          twoWorlds = charge facts + max (charge facts) (charge nativeFacts)
          bounded = withFixtureEnvironment "TIDEPOOL_RETAINED_ORIGINAL_INPUT_BYTES" (show twoWorlds)
      bounded $ withQuietStdout $ withConcurrentCompilerScopes [] $ \runScope -> do
        let narrow = "CanonicalPartialConsumer.usePartial 7"
            wide = "CanonicalPartialConsumer.independent 5 (" ++ narrow ++ ")"
            headerKeys phase event = ["world.cell." ++ phase ++ "_headers_" ++ event ++ ".main:" ++ name | name <- names]
            headerHits = headerKeys "canonical" "reused"
            headerParses = headerKeys "canonical" "parsed"
            driverHits = headerKeys "source" "reused"
            driverParses = headerKeys "source" "parsed"
            attempts = "world.cell.qualified_driver_attempts"
            shared = "world.cell.qualified_driver_reused_modules"
            retained = "world.cell.committed_qualification_reused_modules"
            requireHeaders label evidence counters = forM_ counters $ \(key,values) -> do
              actual <- observed evidence key
              unless (actual == values)
                (fail (label ++ " expected " ++ key ++ " " ++ show values ++ ", got " ++ show actual))
            headers active = [(key,if key `elem` active then [1] else [])
              | key <- headerParses ++ headerHits ++ driverParses ++ driverHits]
            qualified = [(attempts,[1]),(shared,[toInteger (length names)])]
            decodes values = [("exact_iface_decode_reads." ++ name,values) | name <- names]
            coldWork = (retained,[]) : qualified ++ headers headerParses ++ decodes [1]
            warmWork scans = [(scanned,scans),(retained,[toInteger (length names)])
              ,("world.cell.committed_qualification_homes",[toInteger (length names)])] ++ qualified ++ headers [] ++ decodes []
            issue expectedHeaders compiler world reference label generation expression = do
              let projected = "original_support_new_groups"
                  offered = "original_rebound_group_offers"
                  rebound = "original_rebound_group_hits"
                  structures = "original_rebound_structure_hits"
                  onlyStructure = "original_structure_only_offers"
                  counters = [(projected,64),(offered,64),(rebound,64),(structures,64),(onlyStructure,64)]
                    ++ [(key,8) | (key,_) <- expectedHeaders]
                    ++ [("world.cell.source_frontends.main:" ++ name,1) | name <- names]
              (result,evidence,diagnostics) <- captureDiagnosticsWithCounters counters $
                prepareSlice compiler world reference rootB label generation expression
              requireProducts expected result `onException` hPutStrLn stderr diagnostics
              noSelectedFrontends names evidence
              fresh <- observed evidence projected
              offers <- observed evidence offered
              reused <- observed evidence rebound
              -- Each demanded component donates its structure. Only the
              -- consumer can also lend an already normalized raw group here.
              hits <- sum <$> observed evidence structures
              bare <- sum <$> observed evidence onlyStructure
              let expectedStructure = if null offers then (0,0) else (3,2)
              unless ((hits,bare) == expectedStructure)
                (fail (label ++ " unexpected sibling structure reuse: " ++ show (hits,bare,offers)))
              unless (length fresh == if expression == wide then 4 else 3)
                (fail (label ++ " unexpected component count: " ++ show fresh))
              rows <- either (fail . show) pure result
              let independent products = or [defines "CanonicalPartial" "familyValue" group
                    | TList [_,_,_,TList groups] <- Map.findWithDefault [] "CanonicalPartial" products
                    , group <- groups]
              unless (independent expected && not (independent rows))
                (fail "canonical selection did not omit its unrelated exported group")
              requireHeaders label evidence expectedHeaders
              pure (rows,sum fresh,sum offers,sum reused)
        (first,expanded,donor) <- runScope (pure ()) $ \compiler -> do
          reference <- scopedEnsureWorld compiler (ExactInputsRequest identity (CompleteExactInputs packetPath))
            >>= requireReady
          (cold,new,_,_) <- issue coldWork compiler identity reference "slice-cold" 141 narrow
          (warm,additional,_,_) <- issue (warmWork []) compiler identity reference "slice-warm" 151 narrow
          unless (new == 3 && additional == 0 && cold == warm)
            (fail ("canonical warm selection changed or reprojected groups: " ++ show (new,additional)))
          -- A resident entry importing the same two exact owners is already
          -- deferred with its canonical dependency before Make sees the graph.
          let imports = ["import qualified CanonicalPartialConsumer"]
              header = unlines (["{-# LANGUAGE DataKinds, NamedDefaults, FlexibleContexts #-}"
                ,"{{CELL_PRAGMAS}}","module CellCheck where","import Prelude"
                ,"import Control.Monad.Freer (Eff)"] ++ imports ++ ["{{CELL_IMPORTS}}"])
              recipe = ResidentWorldCell ("let answer = " ++ narrow) header "'[]"
              driver = "world.cell.private_drivers"
              direct = "world.cell.direct_driver_modules"
              inMemory = "world.cell.resident_driver_summaries"
          (resident,evidence,diagnostics) <- captureDiagnosticsWithCounters
            [(driver,1),(shared,1),(direct,1),(inMemory,1)] $
            issueCanonicalRecipe (PhysicalCanonical 2 Nothing) compiler identity reference (rootB </> "slice-resident") 154
              imports recipe [(0,PlannedBind 154)] $ \directory -> do
                TList (TString "TPCWPRIVATE2":_) <- readCodecTerm (directory </> "item-0" </> "world-item.cbor")
                -- This callback is after preparation and before publication.
                -- Commit the wider demand from a second lane, then let this
                -- older narrow result finish last against the same owner.
                let extend = runScope (pure ()) $ \peer -> do
                      held <- scopedEnsureWorld peer (ExactInputsRequest identity (ResidentExactInputs reference))
                        >>= requireReady
                      unless (held == reference) (fail "concurrent demand acquired a different realization")
                      (expanded,added,_,_) <- issue (warmWork [0]) peer identity held "slice-peer" 155 wide
                      unless (added == 1 && expanded /= cold)
                        (fail ("peer did not acquire one independent group: " ++ show added))
                      pure expanded
                done <- newEmptyMVar
                expanded <- bracket (forkFinally extend (putMVar done))
                  (\tid -> killThread tid >> void (readMVar done)) $ \_ ->
                    timeout 60000000 (readMVar done) >>= maybe
                      (fail "peer could not publish while a narrow result was pending") (either throwIO pure)
                local <- readSlice directory
                pure (local,expanded)
          (private,peerRows) <- either (fail . show) pure resident `onException` hPutStrLn stderr diagnostics
          requireHeaders "slice-resident" evidence
            [(driver,[1]),(shared,[toInteger (length names)]),(direct,[toInteger (length names)]),(inMemory,[1])]
          unless (private == cold) (fail "private driver changed the selected canonical groups")
          (grown,added,_,_) <- issue (warmWork []) compiler identity reference "slice-grown" 156 wide
          unless (added == 0 && grown == peerRows)
            (fail ("stale narrow publication lost peer projection groups: " ++ show added))
          pure (cold,grown,reference)
        receiver <- runScope (pure ()) $ \compiler -> do
          reference <- scopedEnsureWorld compiler (ExactInputsRequest siblingIdentity (CompleteExactInputs siblingPath))
            >>= requireReady
          let siblingWork = [(scanned,[1]),(retained,[toInteger (length names)])
                ,("world.cell.committed_qualification_homes",[])] ++ qualified ++ headers [] ++ decodes []
          (sibling,fresh,offers,reused) <- issue siblingWork compiler siblingIdentity reference "slice-sibling" 161 narrow
          unless (fresh == 2 && offers == 1 && reused == 1 && sibling == first)
            (fail ("canonical sibling lost selected group evidence: " ++ show (fresh,offers,reused,sibling == first)))
          pure reference
        runScope (pure ()) $ \compiler -> do
          -- Same names, source bytes and compiler. A different selected
          -- primary cannot borrow the committed interface-only qualification.
          -- Import its types without demanding a native execution recipe.
          reference <- scopedEnsureWorld compiler (ExactInputsRequest nativeIdentity (CompleteExactInputs nativePath))
            >>= requireReady
          (result,evidence,diagnostics) <- captureDiagnosticsWithCounters [(key,8) | (key,_) <- coldWork] $
            issueCanonical compiler nativeIdentity reference (nativeRoot </> "slice-native") 164
              ["import qualified CanonicalPartialConsumer"] "let answer = (7 :: Int)"
              [(0,PlannedBind 164)] (const (pure ()))
          either (fail . show) pure result `onException` hPutStrLn stderr diagnostics
          requireHeaders "slice-native" evidence coldWork
        runScope (pure ()) $ \compiler -> do
          missing <- scopedEnsureWorld compiler (ExactInputsRequest identity (ResidentExactInputs donor))
          unless (missing == ExactInputsNeedsAcquisition identity WorldNotResidentOnThisWorker)
            (fail "canonical donor remained available past its eviction")
        runScope (pure ()) $ \compiler -> do
          reference <- scopedEnsureWorld compiler (ExactInputsRequest siblingIdentity (ResidentExactInputs receiver))
            >>= requireReady
          -- The narrower request never imported the independent component.
          -- After eviction only the unrelated native World can be consulted.
          (grown,added,_,_) <- issue (warmWork [1]) compiler siblingIdentity reference "slice-sibling-grown" 166 wide
          unless (added == 1 && grown == expanded)
            (fail ("canonical sibling retained unconsumed offers: " ++ show (added,grown == expanded)))
          -- A fresh direct import still requires discovery of the full graph
          -- even when the canonical part is warm.
          let freshHeader = "world.cell.source_headers_parsed.main:SourceCoordinateFamily"
              mixedWork = [(freshHeader,[1]),(attempts,[]),(shared,[]),(retained,[])] ++ headers (headerHits ++ driverHits)
          (mixed,evidence,diagnostics) <- captureDiagnosticsWithCounters [(key,8) | (key,_) <- mixedWork] $
            issueCanonical compiler siblingIdentity reference (rootB </> "slice-mixed") 171
              ["import qualified CanonicalPartialConsumer","import qualified SourceCoordinateFamily"]
              ("let answer = if SourceCoordinateFamily.dependent SourceCoordinateFamily.Null then " ++ narrow ++ " else 0")
              [(0,PlannedBind 171)] (const (pure ()))
          either (fail . show) pure mixed `onException` hPutStrLn stderr diagnostics
          requireHeaders "slice-mixed" evidence mixedWork
      -- Ordinary startup completion and the World have independent source
      -- custody. Reuse must validate the newly admitted World graph, including
      -- a changed dependency of an otherwise byte-identical importer.
      forM_ [("matching",coordinateSource,True)
            ,("changed-source",coordinateSource <> "\n-- different startup source\n",False)
            ,("changed-dependency",BS8.pack (replaceText "Number Int" "Number Integer"
                (BS8.unpack coordinateSource)),False)] $ \(label,startupSource,reuses) -> do
        let startupRoot = work </> ("startup-" ++ label)
        createDirectory startupRoot
        BS.writeFile (startupRoot </> "SourceCoordinateFamily.hs") startupSource
        BS.writeFile (startupRoot </> "SourceCoordinateDependent.hs") dependentSource
        copyFile "test-source-boot/fixtures/WorldStartupImporter.hs"
          (startupRoot </> "WorldStartupImporter.hs")
        withQuietStdout $ withResidentCompilerScopes [] $ \runScope -> runScope (pure ()) $ \compiler -> do
          startup <- scopedCompile compiler (PreparedProducts Nothing) Set.empty CertifyHomeProductsCompile
            Nothing (startupRoot </> "WorldStartupImporter.hs") [startupRoot] Nothing
          unless (all (`Map.member` pprFinalizedModules startup)
              (map mkModuleName ["SourceCoordinateFamily","SourceCoordinateDependent"]))
            (fail "startup control did not finalize both genuine source dependencies")
          reference <- scopedEnsureWorld compiler (ExactInputsRequest identity (CompleteExactInputs packetPath))
            >>= requireReady
          worldCoordinateIdentity (Just (label,reuses)) firstCoordinate compiler facts reference rootB
  where
    replaceText old new = T.unpack . T.replace (T.pack old) (T.pack new) . T.pack
    coordinateSourceControls work root source = do
      forM_ ["SourceCoordinateWarnings.hs","SourceCoordinateWarningDependency.hs","SourceCoordinateCpp.hs"] $ \name ->
        copyFile ("test-source-boot/fixtures" </> name) (root </> name)
      warned <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty CertifyHomeProductsCompile
        Nothing (root </> "SourceCoordinateWarnings.hs") [root] Nothing
      let warnings = prWarningDiagnostics (pprPipelineResult warned)
          authored = [location | diagnostic <- warnings, "targetWarning" `isInfixOf` dMessage diagnostic
            , Just location <- [dFile diagnostic]]
      unless (any (\(name,line,_,_,_) -> name == "main/SourceCoordinateWarningDependency.hs" && line == 71) authored
          && not (any (isInfixOf "importedWarning" . dMessage) warnings)
          && any (isInfixOf "Tab character" . dMessage) warnings
          && length [() | diagnostic <- warnings, "glasgow-exts" `isInfixOf` dMessage diagnostic] == 1)
        (fail ("target/parser/header warnings or authored LINE ownership changed: " ++ show warnings))
      originalWarningBytes <- BS8.readFile (root </> "SourceCoordinateWarnings.hs")
      let originalWarnings = BS8.unpack originalWarningBytes
      writeFile (root </> "SourceCoordinateWarnings.hs")
        (replaceText "-fglasgow-exts" "-fglasgow-exts -w" originalWarnings)
      muted <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty CertifyHomeProductsCompile
        Nothing (root </> "SourceCoordinateWarnings.hs") [root] Nothing
      unless (null (prWarningDiagnostics (pprPipelineResult muted)))
        (fail "typed preprocessing capture resurrected disabled warnings")
      writeFile (root </> "SourceCoordinateWarnings.hs")
        (replaceText "-fglasgow-exts" "-fglasgow-exts -Werror=deprecated-flags" originalWarnings)
      fatal <- try (void (runPipelineSessionSelected (PreparedProducts Nothing) Set.empty CertifyHomeProductsCompile
        Nothing (root </> "SourceCoordinateWarnings.hs") [root] Nothing)) :: IO (Either SomeException ())
      unless (case fatal of
          Left failure | Just diagnostics <- sourceFailureDiagnostics failure ->
            any (isInfixOf "glasgow-exts" . dMessage) diagnostics
          _ -> False)
        (fail "fatal FileArgs warnings lost their original source-failure outcome")
      writeFile (root </> "SourceCoordinateWarnings.hs") originalWarnings
      let literate = work </> "literate-source"
      createDirectory literate
      BS8.writeFile (literate </> "SourceCoordinateFamily.lhs")
        (BS8.unlines ["> " <> line | line <- BS8.lines source])
      lhs <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty CertifyHomeProductsCompile
        Nothing (literate </> "SourceCoordinateFamily.lhs") [literate] Nothing
      _ <- coordinateFingerprint (prHscEnv (pprPipelineResult lhs))
      cpp <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty CertifyHomeProductsCompile
        Nothing (root </> "SourceCoordinateCpp.hs") [root] Nothing
      finalized <- maybe (fail "CPP control lost its actual compiled module") pure
        (Map.lookup (mkModuleName "SourceCoordinateCpp") (pprFinalizedModules cpp))
      let code = showSDocUnsafe (ppr (cg_binds (finalizedTidyGuts finalized)))
      unless ((root </> "SourceCoordinateCpp.hs") `isInfixOf` code && "AuthoredCPP.hs" `isInfixOf` code)
        (fail "preprocessed __FILE__ or authored line-marker semantics changed")
    coordinateFingerprint environment = do
      home <- maybe (fail "coordinate fixture lost its actual compiled HOME interface") pure
        (lookupHpt (hsc_HPT environment) (mkModuleName "SourceCoordinateFamily"))
      maybe (fail "coordinate fixture lost its compiler-issued Payload fingerprint") (pure . snd)
        (mi_hash_fn (mi_final_exts (hm_iface home)) (mkTcOcc "Payload"))
    coordinateFingerprints environment = do
      payload <- coordinateFingerprint environment
      home <- maybe (fail "coordinate fixture lost its actual dependent HOME interface") pure
        (lookupHpt (hsc_HPT environment) (mkModuleName "SourceCoordinateDependent"))
      dependent <- maybe (fail "coordinate fixture lost its compiler-issued dependent family fingerprint") (pure . snd)
        (mi_hash_fn (mi_final_exts (hm_iface home)) (mkTcOcc "Dependent"))
      pure (payload,dependent)
    worldCoordinateIdentity startup expected compiler facts reference root = do
      let directory = root </> maybe "fresh-coordinate-owner" (("startup-coordinate-" ++) . fst) startup
          template = unlines
            ["{-# LANGUAGE DataKinds, FlexibleContexts #-}","{{CELL_PRAGMAS}}"
            ,"module CellCheck where","import Prelude","import Control.Monad.Freer (Eff)"
            ,"{{CELL_IMPORTS}}","__tidepoolInEffectRow :: Eff '[] value -> Eff '[] value"
            ,"__tidepoolInEffectRow = id","{{CELL_DECLS}}"
            ,"__tidepool_cell_check :: Eff '[] ()"
            ,"__tidepool_cell_check = do { {{CELL_BODY}} ; pure () }"]
          source = unlines ["import qualified SourceCoordinateDependent"
            ,"coordinateProbe = SourceCoordinateDependent.probe"]
          recipe = WorldCellRecipe source template
          identity = worldInputsIdentity facts
      createDirectory directory
      planArgs <- decodeWorldArgs [WorldCellPlan
        (fixtureWorldPlan facts recipe Nothing (directory </> "plan.cbor"))]
      plan <- (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest planArgs) >=> finishCompletion) runBoundWorldCellPlan
      let question = WorldCellPrepareRequest identity reference recipe Nothing plan (BS.replicate 32 31)
            901 [(0,PlannedPrologue 901),(1,PlannedDeclaration 902)] directory (directory </> "prepared.cbor") [] []
          frontend = "world.cell.source_frontends.main:SourceCoordinateFamily"
          dependentFrontend = "world.cell.source_frontends.main:SourceCoordinateDependent"
          startupCounters = ["world.startup_candidates.available","world.startup_candidates.selected"
            ,"world.startup_candidates.selection_refused","world.startup_candidates.frontend_reused"]
      args <- decodeWorldArgs [WorldCellPrepare question]
      (_,evidence,_) <- captureDiagnosticsWithCounters
        ([(frontend,8),(dependentFrontend,8)] ++ [(name,8) | name <- startupCounters]) $
        (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest args) >=> finishCompletion) $ \request -> do
          admitted <- boundWorldCellPreparation request >>= either throwIO pure
          _ <- scopedPrepareWorldCellStage compiler admitted >>= maybe (fail "coordinate World omitted its actual stage") pure
          completed <- scopedCompileWorldCell compiler admitted (PreparedProducts Nothing) Set.empty
          completion <- maybe (fail "coordinate World lacks its source owner") pure
            (completedCompilerWorldCompletion completed)
          let sources = worldCellSources (worldCompilerCompletionInputs completion)
              prepared = completedCompilerResult completed
              dependencies = preparedFreshDependencies prepared
          forM_ ["SourceCoordinateFamily","SourceCoordinateDependent"] $ \name -> do
            captured <- case WorldSources.lookupModule sources name False of
              WorldSources.Present file -> pure file
              _ -> fail ("coordinate World lost the captured source for " ++ name)
            row <- case [node | node <- dependencyModules dependencies, dependencyModuleName node == name] of
              [node] -> pure node
              _ -> fail ("coordinate World lost its dependency module for " ++ name)
            issued <- evaluate (WorldSources.sourceLabel captured) >>= makeStableName
            retained <- evaluate (dependencyModuleSource row) >>= makeStableName
            unless (issued == retained)
              (fail ("World module evidence rebuilt or changed its captured coordinate for " ++ name))
            unless (WorldSources.sourceEvidence captured `elem` dependencySources dependencies)
              (fail ("World dependency evidence lost its captured source for " ++ name))
          actual <- coordinateFingerprints (prHscEnv (pprPipelineResult prepared))
          unless (actual == expected)
            (fail ("fresh World changed the ordinary compiler-issued family ABI: " ++ show expected ++ " /= " ++ show actual))
      observed <- maybe (fail "coordinate source counter unavailable") pure
        (capturedDiagnosticCounterValues evidence frontend)
      dependent <- maybe (fail "coordinate importer counter unavailable") pure
        (capturedDiagnosticCounterValues evidence dependentFrontend)
      case startup of
        Nothing -> unless (sum observed > 0)
          (fail "World coordinate control did not compile its fresh source owner")
        Just (label,reuses) -> do
          let count name = maybe (fail ("startup counter unavailable: " ++ name)) (pure . sum)
                (capturedDiagnosticCounterValues evidence name)
          available <- count "world.startup_candidates.available"
          selected <- count "world.startup_candidates.selected"
          refused <- count "world.startup_candidates.selection_refused"
          reused <- count "world.startup_candidates.frontend_reused"
          unless (available >= 2 && if reuses
              then selected >= 2 && reused >= 2 && sum observed == 0 && sum dependent == 0
              else refused >= 2 && sum observed > 0 && sum dependent > 0)
            (fail ("startup-to-World validation changed: " ++ show
              (label,available,selected,refused,reused,observed,dependent)))
    requireReady ready = case ready of
      ExactInputsReady _ reference _ -> pure reference
      other -> fail ("canonical World fixture could not acquire its actual inputs: " ++ show other)
    observed evidence name = maybe (fail ("counter lacked complete selected evidence: " ++ name)) pure
      (capturedDiagnosticCounterValues evidence name)
    noSelectedFrontends names evidence = forM_ names $ \name -> do
      values <- observed evidence ("world.cell.source_frontends.main:" ++ name)
      unless (sum values == 0)
        (fail ("selected canonical original was recompiled: " ++ name))
    freshInterface result = case result of
      Right products -> case Map.lookup "FreshCanonicalBridge" products of
        Just rows -> do
          selected <- forM rows $ \row -> case row of
            TList [TString "main",TString "FreshCanonicalBridge",TBytes iface,TList groups] ->
              pure (iface,groups)
            _ -> fail "fresh source lost its actual compiled interface identity"
          let identities = map fst selected
              groups = concatMap snd selected
              bytes = BS.concat [body | TBytes body <- groups]
          unless ("main/FreshCanonicalBridge.hs" `BS.isInfixOf` bytes
              && "Authored.hs" `BS.isInfixOf` bytes)
            (fail "fresh error literals lost logical source or authored LINE coordinates")
          case Set.toList (Set.fromList identities) of
            [identity] -> pure identity
            _ -> fail "fresh source interface changed within one World history"
        _ -> fail "fresh source did not issue a compiled product"
      Left refusal -> fail ("fresh source refused: " ++ show refusal)
    requireProducts expected actual = case fmap (Map.delete "FreshCanonicalBridge") actual of
      Right products | Map.keysSet products == Map.keysSet expected ->
        forM_ (Map.toList products) $ \(name,rows) -> case Map.lookup name expected of
          Just [TList [TString "main",TString owner,TBytes iface,TList issuedGroups]] -> do
            selected <- fmap concat $ forM rows $ \row -> case row of
              TList [TString "main",TString actualOwner,TBytes actualIface,TList groups]
                | owner == actualOwner,iface == actualIface,all (`elem` issuedGroups) groups -> pure groups
              _ -> fail "relocated native output replaced an issued interface, body, or import"
            let occurrence = if name == "CanonicalPartial" then "partial" else "usePartial"
            unless (any (defines name occurrence) selected)
              (fail ("relocated native output omitted its actual callable root: " ++ name))
          _ -> fail "root-A canonical fixture has ambiguous native products"
      Left refusal -> fail ("relocated native World preparation refused: " ++ show refusal)
      Right products -> fail ("relocated native World output changed canonical product coverage: " ++ show (Map.keys products))
    defines owner occurrence (TBytes bytes) =
      case deserialiseFromBytes decodeTerm (BL.fromStrict bytes) of
        Right (remaining,TList (TString "TPGRP":TInt 2:_:TList binders:_)) | BL.null remaining ->
          any (\binder -> case binder of
            TList [TString "main",TString name,_,TString value,_] ->
              name == T.pack owner && value == T.pack occurrence
            _ -> False) binders
        _ -> False
    defines _ _ _ = False
    -- An exact scope retains the admitted complete singleton for each
    -- original. A worker's portable delivery archive cannot be used here.
    nativeRows names path = readCodecTerm path >>= \case
      TList [TString "TPMOD",TInt 1,TList [productRow]] -> selectedRows names [productRow]
      _ -> fail "canonical original fixture lost its complete native singleton"
    selectedRows names products = do
      rows <- forM products $ \row -> case row of
        TList [TString "main",TString name,TBytes _,TList groups]
          | T.unpack name `elem` names -> do
              unless (not (null groups)) (fail "canonical original native product has no groups")
              pure (Just (T.unpack name,[row]))
        _ -> pure Nothing
      let issued = [entry | Just entry <- rows]
          result = Map.fromList issued
      unless (length issued == Map.size result)
        (fail "one stage repeated a canonical owner")
      pure result
    prepareSlice compiler identity reference root label generation expression =
      issueCanonical compiler identity reference (root </> label) generation
        ["import qualified CanonicalPartialConsumer"] ("let answer = " ++ expression)
        [(0,PlannedBind generation)] readSlice
    readSlice directory = do
      products <- readUnofferedWorldProducts (directory </> "stage-0")
      let names = ["CanonicalPartial","CanonicalPartialConsumer"]
          selected = [(coverage,row) | (coverage,_,row@(TList [TString "main",TString name,_,_])) <- products
            , elem (T.unpack name) names]
      unless (map fst selected == replicate (length names) SelectedWorldGroups)
        (fail ("canonical standalone cell did not issue selected support: " ++ show (map fst selected)))
      selectedRows names (map snd selected)
    prepare = prepareWith False
    prepareWith sequential compiler identity reference root label generation = do
      let source = if sequential then unlines
            ["import qualified CanonicalPartial", "import qualified CanonicalPartialConsumer"
            ,"let early = CanonicalPartial.partial (Just 7)","readRetained :: Int -> Int"
            ,"readRetained value = CanonicalPartialConsumer.usePartial value","let answer = readRetained 7"]
            else unlines ["import qualified FreshCanonicalBridge","readRetained :: Int -> Int"
              -- Demand each coordinate independently. The missing field in
              -- bridge may make the subsequent call to authored unreachable.
              ,"readRetained value = if value < 0 then FreshCanonicalBridge.authored value else FreshCanonicalBridge.bridge value"
              ,"let answer = readRetained 7"]
          slots = if sequential then [(0,PlannedPrologue generation),(1,PlannedBind (generation+1))
              ,(2,PlannedDeclaration (generation+2)),(3,PlannedBind (generation+3))]
            else [(0,PlannedPrologue generation),(1,PlannedDeclaration (generation+1)),(2,PlannedBind (generation+2))]
      issueCanonical compiler identity reference (root </> label) generation [] source slots $ \directory -> do
        when sequential $ do
          mapM_ (createDirectoryIfMissing True . (directory </>)) ["first-facts","second-facts"]
          first <- readCertificateCodecFacts (directory </> "first-facts")
            (directory </> "stage-1" </> "certified-products.cbor")
          second <- readCertificateCodecFacts (directory </> "second-facts")
            (directory </> "stage-2" </> "certified-products.cbor")
          let firstGroups = [groups | ("main","CanonicalPartial",groups) <- codecCertificateModules first]
              laterOwners = [(unit,name) | (unit,name,_) <- codecCertificateModules second]
              priorEdges = [(ordinal,binder) | CodecSourceOwner "main" "CanonicalPartial" Nothing ordinal binder
                <- codecCertificateOwners second]
          unless (not (null firstGroups) && ("main","CanonicalPartialConsumer") `elem` laterOwners
              && ("main","CanonicalPartial") `notElem` laterOwners
              && any (\(ordinal,binder) -> ordinal `elem` concat firstGroups
                && symbolOccurrence binder == "partial") priorEdges)
            (fail "sequential World history did not consume its prior exact native source owner")
          putStrLn "sequential native seals: retained Partial at stage1, distinct Consumer at stage2, exact prior Source edge"
        rows <- forM [0..length slots-1] $ \ordinal -> do
          products <- readUnofferedWorldProducts (directory </> ("stage-" ++ show ordinal))
          let names = ["CanonicalPartial","CanonicalPartialConsumer","FreshCanonicalBridge"]
              support = [(coverage,row) | (coverage,_,row@(TList [TString "main",TString owner,_,_])) <- products
                , T.unpack owner `elem` names]
          unless (all ((== SelectedWorldGroups) . fst) support)
            (fail "staged canonical support was widened to a complete carrier")
          selectedRows names (map snd support)
        pure (Map.unionsWith (++) rows)
    issueCanonical compiler = issueCanonicalWith (PhysicalCanonical 2 Nothing) compiler
    issueCanonicalWith setup compiler identity reference directory generation imports source slots readProducts = do
      let template = unlines $
            ["{-# LANGUAGE DataKinds, FlexibleContexts, FlexibleInstances, UndecidableInstances, GADTs, StandaloneDeriving #-}"
            ,"{{CELL_PRAGMAS}}","module CellCheck where","import Prelude"
            ,"import Control.Monad.Freer (Eff)"] ++ imports ++ ["{{CELL_IMPORTS}}"
            ,"__tidepoolInEffectRow :: Eff '[] value -> Eff '[] value"
            ,"__tidepoolInEffectRow = id","{{CELL_DECLS}}"
            ,"__tidepool_cell_check :: Eff '[] ()"
            ,"__tidepool_cell_check = do { {{CELL_BODY}} ; pure () }"]
      issueCanonicalRecipe setup compiler identity reference directory generation imports
        (WorldCellRecipe source template) slots readProducts
    issueCanonicalRecipe setup compiler identity reference directory generation imports recipe slots readProducts = do
      root <- rawWorldHex identity
      let planRequest = WorldCellPlanRequest root (WorldCellSyntax [] Nothing) recipe Nothing (directory </> "plan.cbor")
      createDirectory directory
      planArgs <- decodeWorldArgs [WorldCellPlan planRequest]
      plan <- (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest planArgs) >=> finishCompletion) runBoundWorldCellPlan
      let (canonicalCount,makeCount,native) = case setup of
            PhysicalCanonical count exchange -> (count,0,exchange)
            CarriedCanonical exchange -> (0,1,Just exchange)
          question = WorldCellPrepareRequest identity reference recipe Nothing plan (BS.replicate 32 29)
            generation slots directory (directory </> "prepared.cbor") [] []
      args <- decodeWorldArgs [WorldCellPrepare question]
      (withBoundCompilerRequestWithNativeDemand (const (pure ())) native compiler (admitFixtureRequest args) >=> finishCompletion) $ \request -> do
        completions <- prepareWorldCell request
        case completions of
          Left refusal -> pure (Left refusal)
          Right completed -> do
            unless (length completed == length slots) (fail "canonical World fixture lost its ordered stages")
            let work = map preparedCompilationPhasePreparationWork completed
                expected = case (slots,imports) of
                  ([_],[_]) -> work == [PhasePreparationWork
                    { passiveCandidateObservations=0, passiveCanonicalObservations=canonicalCount
                    , checkedPhasePreparations=1, makePhasePreparations=makeCount, passivePhasePreparations=0 }]
                  _ -> sum (map passiveCanonicalObservations work) > 0
                    && all ((== 0) . passivePhasePreparations) work
                    && sum (map checkedPhasePreparations work) > 0
                    && sum (map makePhasePreparations work) > 0
            unless expected (fail (directory ++ " unexpected canonical preparation: " ++ show work))
            products <- readProducts directory
            mapM_ (commitPreparedWorldDependencies request) completed
            pure (Right products)

-- Reuse the genuine compiled HMI Names and admitted World associations. The
-- framed peer supplies observations only; it cannot issue executable products.
sourceBasisConcurrency :: WorldInputFacts -> HscEnv -> IO ()
sourceBasisConcurrency facts environment = do
  uses <- forM [("CanonicalPartial","partial"),("CanonicalPartialConsumer","usePartial")] $ \(owner,occurrence) -> do
    home <- maybe (fail "SOURCE concurrency fixture lost its actual HMI") pure
      (lookupHpt (hsc_HPT environment) (mkModuleName owner))
    identifier <- case [identifier | identifier <- typeEnvIds (md_types (hm_details home))
      , occNameString (nameOccName (varName identifier)) == occurrence] of
      [identifier] -> pure identifier
      _ -> fail "SOURCE concurrency fixture lacks one genuine exported Id"
    symbol <- maybe (fail "SOURCE concurrency Id has no defining owner") pure
      (nameSymbolIdentity "value" (varName identifier))
    reference <- maybe (fail "SOURCE concurrency Id lacks its admitted World Original") pure
      (nameModule_maybe (varName identifier) >>= worldOriginalReferenceFor facts)
    pure (symbol,reference)
  let expected = Map.fromList (zip (map fst uses) [1,2])
      symbolTerm (SymbolIdentity unit owner namespace occurrence parent) = TList
        [TString unit,TString owner,TString namespace,TString occurrence,maybe TNull TString parent]
      generations = [(symbolTerm symbol,generation) | (symbol,generation) <- Map.toList expected]
      respond query = do
          (coordinate,identity,binding) <- case query of
            TList [TString "TPDEPENDENCYQUERY1",TInt 0,TList [coordinate@(TList [_,_,_,binding,identity])]] ->
              pure (coordinate,identity,binding)
            _ -> fail "SOURCE concurrency sent duplicate or non-SOURCE uses"
          generation <- maybe (fail "SOURCE concurrency queried a foreign Id") pure (lookup identity generations)
          -- Use the actual selected Original binding as this controlled peer's
          -- retained observation. Full row validation remains DependencyPlan's.
          let terminal = case binding of
                TList [artifact,scope] -> TList [TList [artifact,scope,TInt 0],TInt 0,binding,identity,TInt (fromIntegral generation)]
                _ -> error "SOURCE concurrency lost the actual binding shape"
              reply = encode (TList [TString "TPDEPENDENCYREPLY1",TInt 0,TList [TList [coordinate,TList [],TList [terminal]]]])
          pure (NativeResolved reply,identity)
      encode = toStrictByteString . encodeTerm
  ((),observed) <- withWorldDependencyPeer facts (BS.replicate 32 2) respond $ \exchange -> do
    basis <- newCompilerDependencyBasis exchange 0
    start <- newEmptyMVar
    let selected = [head uses,last uses,head uses]
        launch use = do
          done <- newEmptyMVar
          thread <- forkFinally (readMVar start >> captureSourceDependencies basis [use]) (putMVar done)
          pure (thread,done)
    bracket (mapM launch selected) (mapM_ (killThread . fst)) $ \tasks -> do
      putMVar start ()
      forM_ tasks $ \(_,done) -> takeMVar done >>= either throwIO pure
    frozen <- freezeDependencyBasis basis
    actual <- frozenDependencyGenerations frozen
    unless (actual == expected) (fail "concurrent SOURCE basis lost its issued row union")
    -- Duplicates after freeze stay memo hits and must not emit frame3.
    captureSourceDependencies basis uses
  unless (sort observed == sort (map fst generations))
    (fail "SOURCE basis lost a distinct row or queried one duplicate twice")

-- One actual worker transaction. Check every frame's stage and sequence
-- independently of which SOURCE or native evidence its peer supplies.
withWorldDependencyPeer :: WorldInputFacts -> BS.ByteString
  -> (Term -> IO (NativeDemandReply,observation))
  -> (NativeDemandExchange -> IO a) -> IO (a,[observation])
withWorldDependencyPeer facts admission respond use = do
  answer <- newEmptyMVar
  let header = "TPNDX001" <> BS.replicate 32 1 <> admission
        <> worldInputsIdentityBytes facts <> worldInputsCompilerIdentityBytes facts <> little 8 (999999999999999999 :: Integer)
      little :: Integral value => Int -> value -> BS.ByteString
      little count value = BS.pack [fromIntegral (value `div` (256 ^ power)) | power <- [0..count-1 :: Int]]
      frame bytes = little 4 (BS.length bytes) <> bytes
      exact handle count = do
        bytes <- BS.hGet handle count
        unless (BS.length bytes == count) (fail "truncated World peer frame")
        pure bytes
      readFrame handle = do
        bytes <- exact handle 4
        let count = sum [fromIntegral byte * 256 ^ power | (power,byte) <- zip [0..3 :: Int] (BS.unpack bytes)]
        unless (count <= 16777216) (fail "unbounded World peer frame")
        exact handle count
      peer input output = do
        BS.hPut input (BS.singleton 1)
        hFlush input
        ack <- exact output 1
        unless (ack == BS.singleton 1) (fail "World peer lost BEGIN")
        BS.hPut input (BS.singleton 6 <> header <> frame "." <> little 4 (0 :: Int))
        hFlush input
        let loop number observations = do
              terminalTag <- exact output 1
              if terminalTag == BS.singleton 4 then do
                event <- exact output 160
                unless (event == header <> little 8 (0 :: Int) <> little 8 (number :: Int))
                  (fail "lost serialized request/stage/sequence")
                (reply,observation) <- readFrame output >>= worldFixtureTerm >>= respond
                let response = case reply of
                      NativeResolved bytes -> BS.singleton 0 <> frame bytes
                      NativeRefused bytes -> BS.singleton 1 <> frame bytes
                BS.hPut input (BS.singleton 5 <> event <> response)
                hFlush input
                loop (number+1) (observation:observations)
              else do
                code <- exact output 4
                report <- readFrame output
                diagnostic <- readFrame output
                outcome <- readMVar answer
                let matches = case outcome of
                      Left _ -> code /= little 4 (0 :: Int)
                      Right _ -> code == little 4 (0 :: Int) && "success" `BS.isInfixOf` report && BS.null diagnostic
                unless (terminalTag == BS.singleton 0 && matches)
                  (fail "World peer terminal differs from the handler's actual outcome")
                BS.hPut input (BS.singleton 0)
                hFlush input
                ended <- exact output 1
                unless (ended == BS.singleton 1) (fail "World peer lost END")
                pure (reverse observations)
        loop 1 []
      handler _ native _ _ = captureCompletion $ do
        exchange <- maybe (fail "lost active World exchange") pure native
        requireNativeDemandOwner exchange admission (worldInputsIdentityBytes facts) (worldInputsCompilerIdentityBytes facts)
        (result,_,_) <- captureDiagnosticsWithCounters [] (try (use exchange))
        putMVar answer result
        either throwIO (const (pure (DiagnosticResponse []))) result
      close handle = void (try (hClose handle) :: IO (Either IOException ()))
      closeRaw descriptor = void (try (closeFd descriptor) :: IO (Either IOException ()))
      pipeHandles = mask $ \_ -> do
        (readFd,writeFd) <- createPipe
        input <- fdToHandle readFd `onException` (closeRaw readFd >> closeRaw writeFd)
        output <- fdToHandle writeFd `onException` (close input >> closeRaw writeFd)
        pure (input,output)
      channels = mask $ \_ ->
        bracketOnError pipeHandles (\(input,output) -> mapM_ close [input,output]) $ \(workerInput,peerInput) -> do
          (peerOutput,workerOutput) <- pipeHandles
          pure (workerInput,peerInput,peerOutput,workerOutput)
      savedStdio = mask $ \_ -> bracketOnError (hDuplicate stdin) close $ \savedInput -> do
        savedOutput <- hDuplicate stdout
        pure (savedInput,savedOutput)
      restoreStdio (savedInput,savedOutput) =
        (hDuplicateTo savedInput stdin `finally` hDuplicateTo savedOutput stdout)
          `finally` mapM_ close [savedInput,savedOutput]
  completed <- timeout 10000000 $
    bracket channels (\(a,b,c,d) -> mapM_ close [a,b,c,d]) $ \(workerInput,peerInput,peerOutput,workerOutput) ->
      bracket savedStdio restoreStdio $ \_ -> do
        hDuplicateTo workerInput stdin
        hDuplicateTo workerOutput stdout
        done <- newEmptyMVar
        bracket (forkFinally (peer peerInput peerOutput `finally` close peerInput) (putMVar done)) killThread $ \_ -> do
          runWorkerLoop (\transaction -> transaction handler)
          takeMVar done >>= either throwIO pure
  observations <- maybe (fail "World peer exceeded its control safeguard") pure completed
  result <- takeMVar answer >>= either (\ex -> throwIO (ex :: SomeException)) pure
  pure (result,observations)

diagnosticCounterCapture :: IO ()
diagnosticCounterCapture = do
  let wanted = "fixture.selected"
      row name count = hPutStrLn stderr ("tidepool-count name=" ++ name ++ " count=" ++ show (count :: Integer))
  (_,counters,display) <- captureDiagnosticsWithCounters [(wanted,2),("fixture.absent",0)] $ do
    -- Cross both the display limit and a streaming chunk boundary with one
    -- unrelated line. Selected rows must remain complete and separately owned.
    hPutStrLn stderr (replicate (4 * 1024 * 1024 + 65526) 'x')
    row wanted 7
    row wanted 9
  unless (capturedDiagnosticCounterValues counters wanted == Just [7,9]
      && capturedDiagnosticCounterValues counters "fixture.absent" == Just []
      && capturedDiagnosticCounterValues counters "unrequested" == Nothing
      && "[compiler diagnostics truncated at 4 MiB]" `isInfixOf` display
      && length display < 4 * 1024 * 1024 + 100
      && null (counterValues wanted display))
    (fail "selected counters depended on the bounded diagnostic display prefix")
  overflow <- try (captureDiagnosticsWithCounters [(wanted,1)] (row wanted 1 >> row wanted 2))
    :: IO (Either DiagnosticCounterCaptureFailure ((),CapturedDiagnosticCounters,String))
  unless (case overflow of
      Left (DiagnosticCounterOccurrenceOverflow name observed bound) -> name == wanted && observed == 2 && bound == 1
      _ -> False)
    (fail "counter occurrence overflow returned partial evidence")
  forM_ ["", " count=broken", " count=1 count=2"] $ \fields -> do
    malformed <- try (captureDiagnosticsWithCounters [(wanted,1)]
      (hPutStrLn stderr ("tidepool-count name=" ++ wanted ++ fields)))
      :: IO (Either DiagnosticCounterCaptureFailure ((),CapturedDiagnosticCounters,String))
    unless (case malformed of Left (DiagnosticCounterMalformed name) -> name == wanted; _ -> False)
      (fail "malformed selected counter returned partial evidence")
  oversized <- try (captureDiagnosticsWithCounters [(wanted,1)]
    (hPutStrLn stderr ("tidepool-count name=" ++ wanted ++ " count=" ++ replicate 4096 '1')))
    :: IO (Either DiagnosticCounterCaptureFailure ((),CapturedDiagnosticCounters,String))
  unless (case oversized of
      Left (DiagnosticCounterRecordTooLong name observed bound) -> name == wanted && observed > bound && bound == 4096
      _ -> False)
    (fail "oversized selected counter omitted its observed usage or returned partial evidence")
  attempted <- newIORef False
  invalid <- try (captureDiagnosticsWithCounters [(wanted,1),(wanted,1)] (writeIORef attempted True))
    :: IO (Either DiagnosticCounterCaptureFailure ((),CapturedDiagnosticCounters,String))
  ran <- readIORef attempted
  unless (not ran && case invalid of Left (DiagnosticCounterSelectionInvalid _) -> True; _ -> False)
    (fail "invalid counter selection ran its action or returned ambiguous evidence")

-- The retained World must own captured HOME bytes, not the request's open
-- arena handles. Exercise actual GHC preparation in a later transaction.
worldTransportRelease :: IO ()
worldTransportRelease = withCapturedWorldContext $ \handles work producer profile parcel _ -> do
  generatedRoot <- lookupEnv "TIDEPOOL_TEST_EFFECTS_DIR" >>= maybe
    (fail "missing declared generated effects source resource") pure
  generated <- captureWorldSourceFiles generatedRoot generatedRoot
  (packet,_) <- writeWorldCellAdmissionPacketWithSources handles work producer profile parcel generated
  facts <- newExactInputOwner >>= \owner -> readWorldInputsWithOwner owner packet
  directory <- canonicalizePath work
  let identity = worldInputsIdentity facts
      template = unlines
        ["{-# LANGUAGE DataKinds, FlexibleContexts #-}","{{CELL_PRAGMAS}}"
        ,"module CellCheck where","import Prelude","import Control.Monad.Freer (Eff)"
        ,"import qualified CanonicalSource","{{CELL_IMPORTS}}"
        ,"__tidepoolInEffectRow :: Eff '[] value -> Eff '[] value"
        ,"__tidepoolInEffectRow = id","{{CELL_DECLS}}"
        ,"__tidepool_cell_check :: Eff '[] ()"
        ,"__tidepool_cell_check = do { {{CELL_BODY}} ; pure () }"]
      recipe = WorldCellRecipe "answer :: CanonicalSource.Answer\nanswer = 42" template
  withRootedCompilerEnvironment directory $ withQuietStdout $
    withFixtureEnvironment "TIDEPOOL_RETAINED_ORIGINAL_INPUT_BYTES" "134217728" $
      withResidentCompilerScopes [] $ \scopes -> do
        reference <- scopes (pure ()) $ \compiler -> do
          outcome <- scopedEnsureWorld compiler (ExactInputsRequest identity (CompleteExactInputs packet))
          case outcome of
            ExactInputsReady actual held WorldRetainedAtAdmission | actual == identity -> pure held
            other -> fail ("transport-release fixture did not retain its World: " ++ show other)
        released <- atomicModifyIORef' handles (\owned -> ([],owned))
        unless (not (null released)) (fail "transport-release fixture owned no input arenas")
        mapM_ hClose released
        removeFile packet
        scopes (pure ()) $ \compiler -> do
          held <- scopedEnsureWorld compiler (ExactInputsRequest identity (ResidentExactInputs reference))
          unless (held == ExactInputsReady identity reference WorldRetainedAtAdmission)
            (fail "closing original transport lost the resident World")
          planArgs <- decodeWorldArgs [WorldCellPlan
            (fixtureWorldPlan facts recipe Nothing (work </> "released-plan.cbor"))]
          plan <- (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest planArgs)
            >=> finishCompletion) runBoundWorldCellPlan
          let question = WorldCellPrepareRequest identity reference recipe Nothing plan
                (BS.replicate 32 48) 18 [(0,PlannedDeclaration 148)]
                (work </> "released") (work </> "released.cbor") [] []
          args <- decodeWorldArgs [WorldCellPrepare question]
          (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest args)
            >=> finishCompletion) $ \request -> do
              completed <- prepareWorldCell request >>= either (fail . show) pure
              unless (length completed == 1) (fail "released-transport World did not compile its declaration")
              mapM_ (commitPreparedWorldDependencies request) completed

-- A parser receipt crosses END; its receiving compilation must reacquire the
-- same logical inputs without borrowing the old worker's realization.
fixtureWorldPlan :: WorldInputFacts -> WorldCellRecipe -> Maybe BS.ByteString -> FilePath -> WorldCellPlanRequest
fixtureWorldPlan facts =
  let lexical = worldInputsLexicalSurface facts
      facade = exactModule . worldDeclarationInterface <$> worldLexicalDeclaration lexical
  in WorldCellPlanRequest (worldInputsIdentityBytes facts) (WorldCellSyntax (worldLexicalImportLines lexical) facade)

concurrentWorldCells :: IO ()
concurrentWorldCells = withCapturedWorldContext $ \handles work producer profile parcel _ -> do
  generatedRoot <- lookupEnv "TIDEPOOL_TEST_EFFECTS_DIR" >>= maybe
    (fail "missing declared generated effects source resource") pure
  generated <- captureWorldSourceFiles generatedRoot generatedRoot
  (packet,_) <- writeWorldCellAdmissionPacketWithSources handles work producer profile parcel generated
  facts <- newExactInputOwner >>= \owner -> readWorldInputsWithOwner owner packet
  directory <- canonicalizePath work
  let identity = worldInputsIdentity facts
      header = unlines
        ["{-# LANGUAGE DataKinds, NamedDefaults #-}", "{{CELL_PRAGMAS}}"
        ,"module CellCheck where","import Prelude","import Control.Monad.Freer (Eff)"
        ,"{{CELL_IMPORTS}}"]
      enter compiler acquisition = do
        ExactInputsReady actual reference _ <- scopedEnsureWorld compiler (ExactInputsRequest identity acquisition)
        unless (actual == identity) (fail "wrong concurrent world")
        pure reference
      issue compiler reference label source = do
        let output = work </> label
            recipe = ResidentWorldCell source header "'[]"
            request = fixtureWorldPlan facts recipe Nothing (output </> "plan.cbor")
        createDirectory output
        planArgs <- decodeWorldArgs [WorldCellPlan request]
        plan <- withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest planArgs) runBoundWorldCellPlan >>= finishCompletion
        let question = WorldCellPrepareRequest identity reference recipe Nothing plan
              (BS.replicate 32 9) 17 [(0,PlannedBind 41)] output (output </> "prepared.cbor") [] []
        args <- decodeWorldArgs [WorldCellPrepare question]
        finishCompletion =<< withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest args) (\bound -> do
          completed <- prepareWorldCell bound >>= either (fail . show) pure
          unless (length completed == 1) (fail ("incomplete " ++ label))
          mapM_ (commitPreparedWorldDependencies bound) completed)
  withRootedCompilerEnvironment directory $ withQuietStdout $
    withConcurrentCompilerScopes [] $ \scopes -> do
      reference <- scopes (pure ()) $ \compiler -> do
        ref <- enter compiler (CompleteExactInputs packet)
        issue compiler ref "warm" "let answer = ()"
        pure ref
      let compile label source = scopes (pure ()) $ \compiler -> do
            ref <- enter compiler (ResidentExactInputs reference)
            unless (ref == reference) (fail "concurrent compiler rebuilt a resident world")
            issue compiler ref label source
          requireType label expected = do
            TList [TString "PrivateBind",TList [_,_,TList [TList [TString "answer",_,_,_,TString actual,_,_]],_]] <-
              readCodecTerm (work </> label </> "item-0" </> "turn.cbor")
            unless (actual == expected) (fail (label ++ " received " ++ show actual))
      reused <- newIORef False
      paused <- newEmptyMVar
      resume <- newEmptyMVar
      done <- newEmptyMVar
      -- Require full sibling publication while the first task has a live
      -- TcGblEnv for the same binder at the same notebook generation.
      let observe line
            | "tidepool-count name=world.cell.expression_scopes " `isPrefixOf` line =
                putMVar paused () >> takeMVar resume
            | "tidepool-count name=world.cell.plan_handoffs " `isPrefixOf` line =
                writeIORef reused True
            | otherwise = pure ()
          first = withCompilerDiagnostics observe (compile "integer" "let answer = (41 :: Int)")
          check = do
            takeMVar paused
            compile "boolean" "let answer = True"
            requireType "boolean" "Bool"
            putMVar resume ()
            readMVar done >>= either throwIO pure
            requireType "integer" "Int"
      bracket (forkFinally first (putMVar done))
        (\tid -> killThread tid >> void (readMVar done)) $ \_ -> do
          result <- timeout 60000000 check
          case result of
            Just () -> readIORef reused >>= flip unless (fail "resident plan was parsed twice")
            Nothing -> fail "second world cell did not complete while the first was typechecking"

      -- Cancelling after parser handoff discards the task without
      -- invalidating the realization or poisoning the next scope.
      let cancel line = when ("tidepool-count name=world.cell.expression_scopes " `isPrefixOf` line)
            (throwIO ThreadKilled)
      cancelled <- try (withCompilerDiagnostics cancel (compile "cancel" "let answer = False"))
      case cancelled of
        Left ThreadKilled -> pure ()
        _ -> fail "typechecking ignored cancellation"
      compile "retry" "let answer = (42 :: Int)"
      requireType "retry" "Int"

      -- An acknowledged lane can still be waiting to enter GHC when a
      -- different transaction fails to restore the shared process.
      opened <- newEmptyMVar
      proceed <- newEmptyMVar
      finished <- newEmptyMVar
      let expectPoison operation = do
            outcome <- captureCompletion operation
            case completionResult outcome of
              BodyFailed failure | fromException failure == Just CompilerTransactionPoisoned -> pure ()
              _ -> fail "pending scope entered GHC after a shared cleanup failure"
          waiter = expectPoison $ scopes (pure ()) $ \compiler -> do
            putMVar opened ()
            takeMVar proceed
            scopedRunGhc compiler (pure ())
      bracket (forkFinally waiter (putMVar finished))
        (\tid -> killThread tid >> void (readMVar finished)) $ \_ -> do
          takeMVar opened
          expectPoison $ scopes (pure ()) $ \compiler -> scopedRunGhc compiler
            (liftIO (throwIO CompilerTransactionPoisoned :: IO ()))
          putMVar proceed ()
          readMVar finished >>= either throwIO pure

worldCellPlanReacquisition :: IO ()
worldCellPlanReacquisition = withCapturedWorldContext $ \handles work producer profile parcel _ -> do
  generatedRoot <- lookupEnv "TIDEPOOL_TEST_EFFECTS_DIR" >>= maybe
    (fail "missing declared generated effects source resource") pure
  generated <- captureWorldSourceFiles generatedRoot generatedRoot
  (packet,_) <- writeWorldCellAdmissionPacketWithSources handles work producer profile parcel generated
  facts <- newExactInputOwner >>= \owner -> readWorldInputsWithOwner owner packet
  directory <- canonicalizePath work
  let identity = worldInputsIdentity facts
      template = unlines
        ["{-# LANGUAGE DataKinds, FlexibleContexts #-}","{{CELL_PRAGMAS}}"
        ,"module CellCheck where","import Prelude","import Control.Monad.Freer (Eff)"
        ,"{{CELL_IMPORTS}}","__tidepoolInEffectRow :: Eff '[] value -> Eff '[] value"
        ,"__tidepoolInEffectRow = id","{{CELL_DECLS}}"
        ,"__tidepool_cell_check :: Eff '[] ()"
        ,"__tidepool_cell_check = do { {{CELL_BODY}} ; pure () }"]
      recipe = WorldCellRecipe "answer :: Int\nanswer = 1" template
      acquire compiler = do
        result <- scopedEnsureWorld compiler (ExactInputsRequest identity (CompleteExactInputs packet))
        case result of
          ExactInputsReady actual reference (WorldActiveOnly (WorldStorageAllowanceExceeded required 0))
            | actual == identity && required > 0 -> pure reference
          other -> fail ("plan reacquisition did not use active-only custody: " ++ show other)
      project = fixtureWorldPlan facts recipe Nothing (work </> "plan.cbor")
      -- Both lexical paths participate in generated-name freshness.
      generic = recipe { worldCellSource="data Choice = Blue | Red"
                       , worldCellTemplate="{-# LANGUAGE StandaloneDeriving #-}\n" ++ template }
      genericPlan = project { worldCellPlanRecipe=generic }
      issue compiler projection = do
        args <- decodeWorldArgs [WorldCellPlan projection]
        (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest args)
          >=> finishCompletion) runBoundWorldCellPlan
  withRootedCompilerEnvironment directory $ withQuietStdout $
    withFixtureEnvironment "TIDEPOOL_RETAINED_ORIGINAL_INPUT_BYTES" "0" $ do
      oldReference <- withResidentCompilerScopes [] $ \scopes -> scopes (pure ()) acquire
      released <- atomicModifyIORef' handles (\owned -> ([],owned))
      unless (not (null released)) (fail "reacquisition fixture owned no old transport")
      mapM_ hClose released
      removeFile packet
      -- The parser has never acquired a World and cannot read the old inputs.
      (plan,changed) <- withResidentCompilerScopes [] $ \scopes -> scopes (pure ()) $ \compiler -> do
        let malformed = recipe { worldCellSource = "pure ()\nlet reply = T.unlines\n  [ \"first\" ]\nrespond reply" }
        refused <- try (issue compiler project { worldCellPlanRecipe = malformed })
        case refused of
          Left (SourceDiagnostics (Diag (Just ("<cell>", 3, 3, 3, _)) DiagError message : _))
            | "parse error" `isInfixOf` message -> pure ()
          Left other -> fail ("World plan lost the authored layout diagnostic: " ++ show other)
          Right _ -> fail "World plan admitted an under-indented continuation"
        bytes <- issue compiler project
        ordinary <- issue compiler genericPlan
        changed <- forM
          [ WorldCellSyntax ["import qualified Prelude as TidepoolCompilerGeneric"] Nothing
          , WorldCellSyntax [] (Just "TidepoolCompilerGeneric") ] $ \syntax -> do
            other <- issue compiler genericPlan {worldCellPlanSyntax=syntax}
            when (other == ordinary) (fail "planning ignored inherited syntax when selecting generated names")
            pure other
        pure (bytes,changed)
      (replacementPacket,_) <- writeWorldCellAdmissionPacketWithSources handles work producer profile parcel generated
      replacement <- newExactInputOwner >>= \owner -> readWorldInputsWithOwner owner replacementPacket
      unless (replacementPacket == packet && worldInputsIdentity replacement == identity)
        (fail "fresh transport changed the logical World identity")
      withResidentCompilerScopes [] $ \scopes -> scopes (pure ()) $ \compiler -> do
        missing <- scopedEnsureWorld compiler (ExactInputsRequest identity (ResidentExactInputs oldReference))
        unless (missing == ExactInputsNeedsAcquisition identity WorldNotResidentOnThisWorker)
          (fail "replacement compiler retained the old World realization")
        reference <- acquire compiler
        unless (reference /= oldReference) (fail "reacquisition reused the old physical realization")
        let question = WorldCellPrepareRequest identity reference recipe Nothing plan
              (BS.replicate 32 47) 17 [(0,PlannedDeclaration 147)]
              (work </> "reacquired") (work </> "reacquired.cbor") [] []
        grant <- either fail pure (compilerExecutionGrant 2)
        (withCompilerExecutor (const (pure ())) grant >=> finishCompletion) $ \executor -> do
          let refuse expected changed = do
                result <- scopedValidateWorldCell compiler grant executor changed
                unless (either (== expected) (const False) result)
                  (fail ("changed plan boundary did not refuse with " ++ show expected))
          forM_ changed $ \other ->
            refuse WorldCellCorrupt question {worldCellPrepareRecipe=generic,worldCellPreparePlan=other}
          refuse WorldCellUnavailable question {worldCellPrepareRealization=oldReference}
          refuse WorldCellUnavailable question {worldCellPrepareIdentity=identity ++ "0"}
          refuse WorldCellCorrupt question {worldCellPrepareRecipe=recipe {worldCellSource="answer :: Int\nanswer = 2"}}
          refuse WorldCellCorrupt question {worldCellPrepareRecipe=recipe {worldCellTemplate=template ++ "\n-- changed template\n"}}
          refuse WorldCellCorrupt question {worldCellPrepareSlots=[(0,PlannedExpression)]}
          refuse WorldCellCorrupt question {worldCellPrepareOperand=Just (WorldCellOperandRequest (work </> "absent-operand") (BS.replicate 32 99) (BS.replicate 32 98))}
        args <- decodeWorldArgs [WorldCellPrepare question]
        (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest args)
          >=> finishCompletion) $ \request -> do
            completed <- prepareWorldCell request >>= either (fail . show) pure
            unless (length completed == 1) (fail "reacquired plan did not compile its actual declaration")
            mapM_ (commitPreparedWorldDependencies request) completed
        repeated <- issue compiler project
        unless (repeated == plan) (fail "logical parser facts changed with their physical realization")

assertLogicalWorldCellPlanReceipt :: BS.ByteString -> IO ()
assertLogicalWorldCellPlanReceipt bytes =
  case deserialiseFromBytes decodeTerm (BL.fromStrict bytes) of
    Right (remaining,TList [TString "TPCELLPLAN10",_,_,_,_,_,_,_])
      | BL.null remaining -> pure ()
    _ -> fail "World parser receipt did not retain exactly its logical fields"

-- Reuse the exact semantic question and stage paths. The only changed input
-- to the producer is the receiver's transport offer.
checkOfferedWorldItem :: CompilerScope -> WorldCellPrepareRequest -> IO ()
checkOfferedWorldItem compiler question = do
  let directory = worldCellPrepareDirectory question
      stage = directory </> "stage-0"
      manifestPath = stage </> "module-product-manifest.cbor"
      packPath = stage </> "module-product-pack.cbor"
      itemPath = directory </> "item-0" </> "world-item.cbor"
  _ <- readUnofferedWorldProducts stage
  fragments <- readFragmentBodies stage
  (offered,missing) <- case fragments of
    body:others -> pure (body,others)
    [] -> fail "World row-offer control needs an issued module"
  manifest <- BS.readFile manifestPath
  item <- BS.readFile itemPath
  certificate <- BS.readFile (stage </> "certified-products.cbor")
  initial <- readCodecTerm (worldCellPrepareOutput question)
  held <- case initial of
    TList [TString "TPCWPREP12",_,_,_,_,_,TList common,_,_] -> do
      let payload path = any (\suffix -> T.isSuffixOf suffix path)
            [".finalized.hi",".finalized.core",".finalized.certificate.cbor"
            ,".finalized.value.hi",".packages.cbor",".dependencies.cbor",".selected.cbor"]
            || any (\prefix -> T.isPrefixOf prefix path)
              ["stage-0/package-interfaces/","stage-0/package-products/"]
      forM [(path,sha) | TList [TString path,TBytes sha] <- common, payload path] $ \(path,sha) -> do
        bytes <- BS.readFile (directory </> T.unpack path)
        unless (SHA.hash bytes == sha) (fail "unoffered World file digest differs from materialized bytes")
        pure (path,sha,BS.length bytes)
    _ -> fail "World offer control lacks its cold file manifest"
  unless (any (\(path,_,_) -> T.isSuffixOf ".finalized.certificate.cbor" path) held)
    (fail "World offer control lacks a source certificate")
  dependency <- readCodecTerm (stage </> "dependencies.cbor")
  case dependency of
    TList [TString "TPCWDEPS2",TBytes seal,TInt size,_,_,_,TBytes domain]
      | [(seal,size)] == [(sha,n) | (path,sha,n) <- held, ".dependencies.cbor" `T.isSuffixOf` path]
      , BS.length domain == 32 -> pure ()
    _ -> fail "World file offer lacks one committed dependency base"
  -- The unoffered request has settled. Keep its whole output tree, including
  -- the write-once typed session generations, before reusing the same paths.
  renameDirectory directory (directory ++ "-unoffered")
  createDirectory directory
  let key = (SHA.hash offered,fromIntegral (BS.length offered))
      files = Set.toAscList (Set.fromList [(sha,fromIntegral size) | (_,sha,size) <- held])
  args <- decodeWorldArgs [WorldCellPrepare question {worldCellPrepareRowOffer=[key],worldCellPrepareFileOffer=files}]
  (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest args) >=> finishCompletion) $ \request -> do
    completed <- prepareWorldCell request >>= either (fail . show) pure
    unless (length completed == 1) (fail "offered World lost its issued stage")
    mapM_ (commitPreparedWorldDependencies request) completed
  packed <- readCodecTerm packPath
  offeredManifest <- BS.readFile manifestPath
  offeredItem <- BS.readFile itemPath
  offeredCertificate <- BS.readFile (stage </> "certified-products.cbor")
  offeredDependency <- readCodecTerm (stage </> "dependencies.cbor")
  unless (certificate == offeredCertificate && packed == TList [TString "TPFRAGPACK",TInt 1,TList (map TBytes missing)]
      && manifest == offeredManifest && item == offeredItem && dependency == offeredDependency)
    (fail "World row offer changed the item, semantic manifest or unoffered module bytes")
  receipt <- readCodecTerm (worldCellPrepareOutput question)
  case receipt of
    TList [TString "TPCWPREP12",_,_,_,TList [TString "prepared",TList [TList [TInt 0,TInt generation,TBytes itemSha]]],_,TList common,_,_]
      | [(0,PlannedBind expected)] <- worldCellPrepareSlots question
      , toInteger generation == toInteger expected, itemSha == SHA.hash item -> do
          let actual = [(path,sha,size) | TList [TString path,TBytes sha,TInt size] <- common]
              bundled = any (\(path,_,_) -> T.isSuffixOf ".packages.cbor" path && T.count "." path == 2) held
              expectedFiles = [(path,sha,size) | (path,sha,size) <- held,
                not (bundled && "stage-0/package-products/" `T.isPrefixOf` path)]
          unless (actual == expectedFiles) (fail "World file offer changed names, seals, sizes or order")
          when (bundled && any (\row -> case row of
                  TList (TString path:_) -> "stage-0/package-products/" `T.isPrefixOf` path
                  _ -> False) common)
            (fail "held relation redundantly transferred package products")
          forM_ held $ \(path,_,_) -> do
            exists <- doesFileExist (directory </> T.unpack path)
            when exists (fail "World re-materialized a receiver-held file")
    _ -> fail "offered World receipt differs from the unoffered item's identity"

-- The same envelope in two targets has distinct child coordinates. Both
-- occurrences, their ordered imports and their shared bodies survive a hit.
packageRelationRetention :: IO ()
packageRelationRetention = do
  owner <- newExactInputOwner
  let hold = acquireWorldPackageRelation (Just owner)
      seal = BS.replicate 32
      code = Schema.PackageCodeOwner "unit" "Module" (seal 1) (seal 2) (seal 3) (seal 4)
      ident name = SymbolIdentity "unit" "Module" "value" name Nothing
      envelope = Schema.ProgramEnvelope Schema.schemaVersion "test" "toolchain" Schema.executionAbiVersion
        (Schema.TargetDescriptor Schema.X86_64 Schema.LittleEndian 64 64 "sysv64" [])
      group name refs = prepareProjectedGroupEncoding (ProjectedGroup 0 [ident name]
        (Schema.ProjectedGroupBody envelope []
          [Schema.GlobalDecl (ident dep) Schema.LiftedRefRep Nothing False Nothing | dep <- refs]
          [] [] [] (Schema.TypeGraph mempty mempty) [] [] Nothing))
      first = (code, group "A" ["B","A"])
      second = (code, group "B" [])
      pair = [first,second]
      inputs = [pair,pair]
      allowance = optionalInputByteLimit (exactInputRetentionLimits owner)
      shared relation = mapM (\body -> evaluate (artifactBytes body) >>= makeStableName)
        (packageRelationEncodings relation ++ map snd (packageProducts relation))
      miss rows = do
        (reused,_) <- hold rows
        when reused (fail "package relation reuse crossed ordered facts or budget")
  (warm,relation) <- hold inputs
  let exported = packageExports relation
      products = packageProducts relation
  unless (not warm && length products == 2 && packageProductCount relation == 2
      && packageProductBytes relation == sum [toInteger (artifactLength body) | (_,body) <- products]
      && map (Map.lookup (ident "A")) exported == [Just 0,Just 2]
      && map (Map.lookup (ident "B")) exported == [Just 1,Just 3])
    (fail "package relation collapsed distinct target occurrences")
  [left,right] <- pure (packageRelationEncodings relation)
  unless (artifactBytes left == artifactBytes right) (fail "same local rows changed at a different offset")
  wire <- worldFixtureTerm (artifactBytes left)
  case wire of
    TList [TString "TPCWPKG",TInt 1,TList rows,_]
      | [[n | TList [TString "local",TInt n] <- children]
        | TList [_,_,_,_,_,_,TList children] <- rows] == [[1,0],[]] -> pure ()
    _ -> fail "shared envelope imports crossed target boundaries"
  (_,charge,_) <- moduleRowRetention owner
  unless (charge > sum [toInteger (BS.length (artifactBytes body)) |
      body <- packageRelationEncodings relation ++ map snd products] && charge <= allowance)
    (fail "package relation did not charge its key and bodies together")
  (reused,again) <- hold inputs
  before <- shared relation
  after <- shared again
  unless (reused && before == after) (fail "hit rebuilt immutable package files")
  (shifted,one) <- hold [pair]
  unless (shifted && packageExports one == [head exported])
    (fail "removing a preceding target rebuilt or misnumbered the surviving package table")
  (appended,two) <- hold [[second],pair]
  when appended (fail "unseen preceding item counted as a complete hit")
  later <- evaluate (artifactBytes (last (packageRelationEncodings two))) >>= makeStableName
  (survived,single) <- hold [pair]
  earlier <- evaluate (artifactBytes (head (packageRelationEncodings single))) >>= makeStableName
  unless (survived && later == earlier && packageExports single == packageExports one)
    (fail "dropping a distinct earlier item rebuilt ordered package links")
  forM_ [[reverse pair,pair],[[],pair,pair],[[first,second],[(code,group "A" ["A","B"]),second]]]
    (\changed -> miss changed >> void (hold inputs))
  forM_ [code {Schema.packageCodeCompilerSha256=seal 5},code {Schema.packageCodeProfileSha256=seal 5}
        ,code {Schema.packageCodeInterfaceSha256=seal 5},code {Schema.packageCodeDefiningVersionSha256=seal 5}]
    (\changed -> miss [[(changed,snd first),second],pair] >> void (hold inputs))
  forM_ [[[first],[second]],[[second,second]],[[(code {Schema.packageCodeProfileSha256=""},snd second)]]]
    (\invalid -> case issuePackageRelation invalid of
      Left _ -> pure ()
      Right _ -> fail "package relation accepted a missing import, duplicate export or malformed seal")
  commitWorldInputRetention owner emptyWorldPayloads allowance (pure ())
  miss inputs
  miss inputs
  kept <- moduleRowRetention owner
  unless (kept == (0,0,0)) (fail "package relation exceeded the optional retention budget")

-- Use a small projected application so one fact can be varied at a time.
-- The argument thunk fails if entered. The callee's other parameter may
-- escape from a nested closure even when the outer expression is a let.
unusedArgumentBoundaries :: IO ()
unusedArgumentBoundaries = do
  let symbol = SymbolIdentity "pkg" "Defs" "value" "arbitrary" Nothing
      entry = SymbolIdentity "main" "Driver" "value" "entry" Nothing
      envelope = Schema.ProgramEnvelope Schema.schemaVersion "profile" "ghc" Schema.executionAbiVersion
        (Schema.TargetDescriptor Schema.X86_64 Schema.LittleEndian 64 64 "sysv64" [])
      graph = Schema.TypeGraph mempty mempty
      lifted = Schema.LiftedRefRep
      result = Schema.Returns [lifted]
      sid = Schema.SignatureId 0
      sidThunk = Schema.SignatureId 1
      sig = Schema.Signature [lifted,lifted] result
      signatures = [sig, Schema.Signature [] result]
      a = Schema.ValueId 1
      b = Schema.ValueId 2
      arg = Schema.Ref . Schema.Local
      top name rhs = Schema.NonRecursive (Schema.TopBinding name (Schema.HeapBinding (Schema.ValueId 0) rhs))
      producer contract expr = Schema.ProjectedGroup 0 [symbol] $ Schema.ProjectedGroupBody envelope
        [contract,Schema.Signature [] result] [] [] [] [top symbol (Schema.Function sid [a,b] [] expr)] graph [] [] Nothing
      first = producer sig (Schema.Return [arg a])
      slot = Schema.GlobalDecl symbol lifted (Just sid) True Nothing
      operation = Schema.OperationDecl (Schema.WiredInErrorIdentity Schema.WiredImpossible) sidThunk
      failure = Schema.HeapBinding b (Schema.Thunk sidThunk Schema.Memoize [] (Schema.Operation (Schema.OperationId 0) []))
      call slots = Schema.Call (Schema.Ref (Schema.Global (Schema.GlobalId 0))) sid slots
      input actual = Schema.Let (Schema.NonRecursive failure) (call actual)
      target decl expr = Schema.WireProgram envelope (signatures ++ [Schema.Signature [lifted] result])
        [decl] [] [operation] [top entry (Schema.Function (Schema.SignatureId 2) [a] [] expr)]
        (Schema.ValueId 0) graph [] [] Nothing
      original = target slot (input [arg a,arg b])
      optimize body = omitAbsentArguments [symbol] (Map.singleton symbol body)
      same reason before after = unless (before == after) $ fail reason
      keep reason body program = same reason program (optimize body program)
      nested = Schema.HeapBinding (Schema.ValueId 3) (Schema.Thunk sidThunk Schema.Memoize [Schema.Local b] (Schema.Return [arg b]))
  same "call did not preserve ABI, authority or the first argument"
    (target slot (call [arg a,Schema.Rubbish lifted])) (optimize first original)
  same "a missing acquisition changed the target" original (omitAbsentArguments [] (Map.singleton symbol first) original)
  keep "retained import" first (target (slot { Schema.globalRequiredGeneration = Just 7 }) (input [arg a,arg b]))
  keep "not known evaluated" first (target (slot { Schema.globalRequiredEvaluated = False }) (input [arg a,arg b]))
  keep "partial application" (producer sig (Schema.Return [arg b])) (target slot (input [arg b]))
  keep "oversaturated application" first (target slot (input [arg a,arg b,arg a]))
  keep "wrong selected binder" (first { projectedBinders = [symbol { symbolUnit = "other" }] }) original
  keep "capture-dependent proof" first (target slot (Schema.Let (Schema.NonRecursive
    (Schema.HeapBinding b (Schema.Thunk sidThunk Schema.Memoize [Schema.Local a] (Schema.Return [arg a]))))
    (call [arg a,arg b])))
  keep "incompatible signature" (producer (Schema.Signature [lifted,lifted] Schema.NoSuccess) (Schema.Return [arg a])) original
  keep "forcing a potentially failing argument" (producer sig (Schema.Enter (arg b) sidThunk)) original
  keep "captured argument" (producer sig (Schema.Let (Schema.NonRecursive nested) (Schema.Return [arg (Schema.ValueId 3)]))) original
  keep "use in a join" (producer sig (Schema.LetJoins
    (Schema.NonRecursive (Schema.JoinBinding (Schema.JoinId 0) sidThunk [] (Schema.Return [arg b])))
    (Schema.Jump (Schema.JoinId 0) []))) original
  same "live argument shared with an unused slot lost its thunk"
    (target slot (input [arg b,Schema.Rubbish lifted]))
    (optimize first (target slot (input [arg b,arg b])))

-- Force membership under a real typed segment, with an effect away from
-- the head of the row. An ordinary module can float this proof to a sibling.
unusedPackageEvidence :: IO ()
unusedPackageEvidence = withCapturedWorldContext $ \handles work producer profile parcel _ -> do
  generatedRoot <- lookupEnv "TIDEPOOL_TEST_EFFECTS_DIR" >>= maybe
    (fail "missing declared generated effects source resource") pure
  generated <- captureWorldSourceFiles generatedRoot generatedRoot
  let support = BS8.unlines
        ["{-# LANGUAGE FlexibleContexts, MonoLocalBinds #-}", "module Evidence where"
        ,"import Control.Monad.Freer (Eff,Member,send)"
        ,"instance MonadFail (Eff effects) where fail = error"
        ,"{-# NOINLINE request #-}", "request :: Member Maybe effects => Int -> Eff effects Int"
        ,"request n = send (Just n)"]
      template = unlines
        ["{-# LANGUAGE DataKinds, FlexibleContexts #-}", "{{CELL_PRAGMAS}}"
        ,"module CellCheck where","import Prelude","import Control.Monad.Freer (Eff)"
        ,"import qualified Evidence", "{{CELL_IMPORTS}}"
        ,"type Effects = '[[], Either Bool, Either Int, Either Char, Maybe]"
        ,"__tidepoolInEffectRow :: Eff Effects value -> Eff Effects value"
        ,"__tidepoolInEffectRow = id", "{{CELL_DECLS}}"
        ,"__tidepool_cell_check :: Eff Effects ()"
        ,"__tidepool_cell_check = do { {{CELL_BODY}} ; pure () }"]
      recipe = WorldCellRecipe "answer <- Evidence.request 17" template
      output = work </> "evidence"
  (packet,_) <- writeWorldCellAdmissionPacketWithSources handles work producer profile parcel
    (("Evidence.hs",support):generated)
  facts <- newExactInputOwner >>= \owner -> readWorldInputsWithOwner owner packet
  directory <- canonicalizePath work
  createDirectory output
  let identity = worldInputsIdentity facts
  withRootedCompilerEnvironment directory $ withQuietStdout $
    withResidentCompilerScopes [] $ \scopes -> scopes (pure ()) $ \compiler -> do
      ExactInputsReady _ reference _ <- scopedEnsureWorld compiler
        (ExactInputsRequest identity (CompleteExactInputs packet))
      planArgs <- decodeWorldArgs [WorldCellPlan
        (fixtureWorldPlan facts recipe Nothing (work </> "plan.cbor"))]
      plan <- (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest planArgs)
        >=> finishCompletion) runBoundWorldCellPlan
      let question = WorldCellPrepareRequest identity reference recipe Nothing plan
            (BS.replicate 32 9) 17 [(0,PlannedBind 41)] output (output </> "prepared.cbor") [] []
      args <- decodeWorldArgs [WorldCellPrepare question]
      (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest args)
        >=> finishCompletion) $ \request -> do
          completed <- prepareWorldCell request >>= either (fail . show) pure
          mapM_ (commitPreparedWorldDependencies request) completed
      TList fields <- readCodecTerm (output </> "item-0" </> "__prepared.prepared.cbor")
      TList globals:_:_:TList frames:_ <- pure (drop 7 fields)
      names <- forM globals $ \global -> do
        TList (TList [_,_,_,TString name,_]:_) <- pure global
        pure name
      let calls = [(names !! index,arguments)
            | TList [TInt 2,TList [TInt 0,TList [TInt 1,TInt index]],_,TList arguments] <- frames]
          absent = TList [TInt 3,TList [TInt 1]]
      unless ("$fIfNotFoundt:w" `elem` names && "$fIfNotFoundt:w" `notElem` map fst calls
          && case lookup "$fMembertr" calls of
            Just [index,proof] -> index /= absent && proof == absent
            _ -> False) $
        fail ("expected an intact row index and one absent argument, got " ++ show (length frames,names,calls))

-- Reconstruct every package owner and import slot from a single target's
-- physical envelopes. The repeated request receives only the file offer.
worldPackageRelationOffers :: IO ()
worldPackageRelationOffers = withCapturedWorldContext $ \handles work producer profile parcel _ -> do
  packageRelationRetention
  generatedRoot <- lookupEnv "TIDEPOOL_TEST_EFFECTS_DIR" >>= maybe
    (fail "missing declared generated effects source resource") pure
  generated <- captureWorldSourceFiles generatedRoot generatedRoot
  let support = BS8.unlines
        ["module APackage where","import Data.List (reverse)"
        ,"{-# NOINLINE backwards #-}","backwards :: [Int] -> [Int]","backwards = reverse"]
      template = unlines
        ["{-# LANGUAGE DataKinds, FlexibleContexts #-}","{{CELL_PRAGMAS}}"
        ,"module CellCheck where","import Prelude","import Control.Monad.Freer (Eff)"
        ,"import qualified APackage","{{CELL_IMPORTS}}"
        ,"__tidepoolInEffectRow :: Eff '[] value -> Eff '[] value"
        ,"__tidepoolInEffectRow = id","{{CELL_DECLS}}"
        ,"__tidepool_cell_check :: Eff '[] ()"
        ,"__tidepool_cell_check = do { {{CELL_BODY}} ; pure () }"]
      output = work </> "package-relation"
      stage = output </> "stage-0"
      recipe = WorldCellRecipe "let answer = APackage.backwards [1,2]" template
  (packet,_) <- writeWorldCellAdmissionPacketWithSources handles work producer profile parcel
    (("APackage.hs",support):generated)
  facts <- newExactInputOwner >>= \owner -> readWorldInputsWithOwner owner packet
  directory <- canonicalizePath work
  createDirectory output
  let identity = worldInputsIdentity facts
  withRootedCompilerEnvironment directory $ withQuietStdout $
    withResidentCompilerScopes [] $ \scopes -> scopes (pure ()) $ \compiler -> do
      ExactInputsReady _ reference _ <- scopedEnsureWorld compiler
        (ExactInputsRequest identity (CompleteExactInputs packet))
      planArgs <- decodeWorldArgs [WorldCellPlan
        (fixtureWorldPlan facts recipe Nothing (work </> "plan.cbor"))]
      plan <- (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest planArgs)
        >=> finishCompletion) runBoundWorldCellPlan
      let question = WorldCellPrepareRequest identity reference recipe Nothing plan
            (BS.replicate 32 9) 17 [(0,PlannedBind 41)] output (output </> "prepared.cbor") [] []
          reuse = "world_package_relation_reused"
          readBytes = "certified_package_capture_read_bytes"
          reusedBytes = "certified_package_capture_reused_bytes"
      args <- decodeWorldArgs [WorldCellPrepare question]
      (_,counts,_) <- captureDiagnosticsWithCounters [(reuse,2),(readBytes,2),(reusedBytes,2)] $ do
        (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest args)
          >=> finishCompletion) $ \request -> do
            completed <- prepareWorldCell request >>= either (fail . show) pure
            mapM_ (commitPreparedWorldDependencies request) completed
        TList [TString "TPCERT",TInt 16,TList fields] <- readCodecTerm (stage </> "certified-products.cbor")
        let links = reverse fields
        (bodySeal,size) <- case links of
          _:TList [TInt 7,TBytes stageSeal,ref@(TList [TList [owner,TList [TBytes sha,TInt len]]]),targets,homes,originals]:_ -> do
            unless (stageSeal == SHA.hash (encode (TList [TInt 4,ref,targets,homes,originals])))
              (fail "World package stage did not commit to its relation and current roots")
            TList [TString "TPCERT",TInt 14,TList [TString "segment-item",_,_,TList
              [TInt 3,TBytes itemSeal,_,target,roots,itemHomes,itemOriginals]]] <-
              readCodecTerm (output </> "item-0" </> "certified-products.cbor")
            unless (owner == target && stageSeal == itemSeal && targets == TList [TList [target,roots]]
                && homes == itemHomes && originals == itemOriginals)
              (fail "item selection lost its stage commitment or exact package roots")
            pure (sha,len)
          _ -> fail "World support stage did not factor the package relation"
        names <- listDirectory stage
        [file] <- pure [name | name <- names, length name == 64 + length (".packages.cbor" :: String)
                              , ".packages.cbor" `isSuffixOf` name]
        body <- BS.readFile (stage </> file)
        unless (file == digest body ++ ".packages.cbor" && SHA.hash body == bodySeal && BS.length body == size)
          (fail "World package relation file differs from its descriptor")
        TList [TString "TPCWPKG",TInt 1,TList rows,TList products] <- readCodecTerm (stage </> file)
        envelopes <- sort <$> listDirectory (stage </> "package-products")
        expected <- forM envelopes $ \name -> do
          let path = "package-products" </> name
          bytes <- BS.readFile (stage </> path)
          pure (TList [TString (T.pack path),TBytes (SHA.hash bytes)])
        let selected = Set.fromList [seal | TList (_:TBytes seal:_) <- rows]
        unless (not (null rows) && products == expected
            && selected == Set.fromList [seal | TList [_,TBytes seal] <- expected])
          (fail "World package products differ from the complete physical inventory")
        groups <- forM (zip [0..] rows) $ \(i,row) -> do
          TList [TInt ordinal,TBytes seal,u,m,iface,version,TList imports] <- pure row
          [path] <- pure [p | TList [TString p,TBytes sha] <- products, seal == sha]
          TList [TString "TPPACKAGEGROUP1",TList [unit,name,TBytes actualProducer,TBytes actualProfile,hi,v],TBytes payload] <-
            readCodecTerm (stage </> T.unpack path)
          unless (i == ordinal && [u,m,iface,version] == [unit,name,hi,v]
              && actualProducer == producer && actualProfile == profile)
            (fail "World occurrence identity differs from its defining product")
          case deserialiseFromBytes decodeTerm (BL.fromStrict payload) of
            Right (rest,TList (TString "TPGRP":TInt 2:_:TList binders:_:_:_:_:_:_:TList globals:_))
              | BL.null rest -> pure (i,binders,globals,imports)
            _ -> fail "malformed package group in World product"
        let exports = [(encode binder,i) | (i,binders,_,_) <- groups, binder <- binders]
            owners = Map.fromList exports
        unless (length exports == Map.size owners) (fail "one World target repeated a package binder")
        forM_ groups $ \(_,_,globals,imports) -> do
          required <- forM globals $ \input -> do
            TList (binder:_) <- pure input
            Just i <- pure (Map.lookup (encode binder) owners)
            pure (TList [TString "local",TInt i])
          unless (required == imports) (fail "package relation changed an ordered import slot")
        checkOfferedWorldItem compiler question
        exists <- doesFileExist (stage </> file)
        when exists (fail "World rewrote its offered package relation")
      let observed = capturedDiagnosticCounterValues counts
      case (observed readBytes, observed reusedBytes) of
        (Just [cold,0],Just [0,warm]) | cold > 0 && cold == warm -> pure ()
        other -> fail ("World offered sidecar interfaces were reread or omitted: " ++ show other)
      unless (capturedDiagnosticCounterValues counts reuse == Just [0,1])
        (fail "World package relation did not reuse its sealed products and links")

      -- A package-using target without a HOME support table still owns its
      -- occurrence roots and a separate relation under the same contract.
      -- Replay previous package offers with the correct digests and
      -- incorrect lengths. Every common interface must be written again.
      TList [TString "TPCWPREP12",_,_,_,_,_,TList offeredFiles,_,_] <- readCodecTerm (worldCellPrepareOutput question)
      let wrongSizes = Map.fromList [(sha,fromIntegral size + 1)
            | TList [TString path,TBytes sha,TInt size] <- offeredFiles
            , "stage-0/package-interfaces/" `T.isPrefixOf` path]
          inlineDirectory = work </> "inline-package"
          inlineStage = inlineDirectory </> "stage-0"
          inlineTemplate = unlines (filter (/= "import qualified APackage") (lines template))
          prepareInline flag path = do
            let inlineRecipe = WorldCellRecipe "let answer = (reverse :: [Int] -> [Int])"
                  ("{-# OPTIONS_GHC " ++ flag ++ " #-}\n" ++ inlineTemplate)
            createDirectory path
            inlinePlanArgs <- decodeWorldArgs [WorldCellPlan
              (fixtureWorldPlan facts inlineRecipe Nothing (path </> "plan.cbor"))]
            inlinePlan <- (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest inlinePlanArgs)
              >=> finishCompletion) runBoundWorldCellPlan
            inlineArgs <- decodeWorldArgs [WorldCellPrepare question
              { worldCellPrepareRecipe=inlineRecipe, worldCellPreparePlan=inlinePlan
              , worldCellPrepareFileOffer=Map.toAscList wrongSizes
              , worldCellPrepareSlots=[(0,PlannedBind 42)], worldCellPrepareDirectory=path
              , worldCellPrepareOutput=path </> "prepared.cbor" }]
            (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest inlineArgs)
              >=> finishCompletion) $ \request -> do
                completed <- prepareWorldCell request
                forM_ completed (mapM_ (commitPreparedWorldDependencies request))
                pure (() <$ completed)
      -- The previous cell loaded the ordinary interfaces. The new cell
      -- cannot select another build of those packages through a file pragma.
      forM_ ["-dynamic","-prof"] $ \flag -> do
        outcome <- prepareInline flag (work </> ("incompatible" ++ flag))
        unless (outcome == Left WorldCellUnsupported)
          (fail ("World accepted a different package interface profile " ++ show (flag,outcome)))
      prepareInline "-threaded" inlineDirectory >>= either (fail . show) pure
      TList [TString "TPCWPREP12",_,_,_,_,_,TList inlineFiles,_,_] <- readCodecTerm (inlineDirectory </> "prepared.cbor")
      let repeated = [(path,sha,rest) | TList (TString path:TBytes sha:rest) <- inlineFiles, Map.member sha wrongSizes]
      when (null repeated) (fail "inline stage lacked a repeated interface for the wrong-size offer")
      forM_ repeated $ \(path,sha,rest) -> do
        bytes <- BS.readFile (inlineDirectory </> T.unpack path)
        unless (null rest && SHA.hash bytes == sha && Map.lookup sha wrongSizes == Just (fromIntegral (BS.length bytes) + 1))
          (fail "wrong-size offer replaced the selected package interface")
      TList [TString "TPCERT",TInt 17,TList
        [TString "segment-originals-manifest",_,TList [_],_,_,_,_,_
        ,TList [TInt 7,TBytes stageSeal,ref@(TList [TList [_,TList [TBytes seal,TInt len]]]),targets,homes,originals]]] <-
        readCodecTerm (inlineStage </> "certified-products.cbor")
      [file] <- filter (\name -> length name == 64 + length (".packages.cbor" :: String)
          && ".packages.cbor" `isSuffixOf` name) <$> listDirectory inlineStage
      body <- BS.readFile (inlineStage </> file)
      unless (stageSeal == SHA.hash (encode (TList [TInt 4,ref,targets,homes,originals]))
          && SHA.hash body == seal && BS.length body == len && file == digest body ++ ".packages.cbor")
        (fail "inline HOME package roots lost their defining relation")
      TList [TString "TPCWPKG",TInt 1,TList (_:_),TList (_:_)] <- readCodecTerm (inlineStage </> file)
      pure ()

-- Compare staged selections to an independently certified ordinary module,
-- including an unrelated export reached only by a later declaration.
worldSelectedHomeSupport :: IO ()
worldSelectedHomeSupport = withCapturedWorldContext $ \handles work producer profile parcel _ -> do
  generatedRoot <- lookupEnv "TIDEPOOL_TEST_EFFECTS_DIR" >>= maybe
    (fail "missing declared generated effects source resource") pure
  generated <- captureWorldSourceFiles generatedRoot generatedRoot
  -- A source-only dependency gives the checked phase two consecutive
  -- memo hits without adding an executable edge to the selected groups.
  let support = BS8.unlines
        ["{-# OPTIONS_GHC -Wno-orphans #-}"
        ,"module Selection (supportEntry, independent, laterOnly, viaLeaf) where","import SelectionEvidence ()"
        ,"{-# NOINLINE supportLeaf #-}", "supportLeaf :: Bool -> Bool", "supportLeaf x = not x"
        ,"{-# NOINLINE independent #-}", "independent :: Bool -> Bool", "independent x = x"
        ,"{-# NOINLINE laterOnly #-}", "laterOnly :: Bool -> Bool -> Bool", "laterOnly x y = if x then y else x"
        ,"{-# NOINLINE viaLeaf #-}", "viaLeaf :: Bool -> Bool", "viaLeaf x = supportLeaf x"
        ,"{-# NOINLINE supportEntry #-}", "supportEntry :: Bool -> Bool"
        ,"supportEntry x = supportLeaf (supportLeaf x)"]
      -- Selection imports these instances transitively. Preview must keep
      -- both owners even when the driver never receives a HOME interface.
      evidence = BS8.unlines
        ["{-# LANGUAGE FlexibleInstances, TypeFamilies #-}","{-# OPTIONS_GHC -Wno-orphans #-}"
        ,"module SelectionEvidence where","import Prelude"
        ,"class SelectionClass a","instance SelectionClass Bool"
        ,"instance Eq (Bool -> Bool) where f == g = f False == g False && f True == g True"
        ,"type family SelectionFamily a","type instance SelectionFamily Bool = Bool"]
      template extra package = unlines
        ["{-# LANGUAGE DataKinds, FlexibleContexts #-}","{-# OPTIONS_GHC -Wincomplete-patterns #-}","{{CELL_PRAGMAS}}"
        ,"module CellCheck where","import Prelude","import Control.Monad.Freer (Eff)"
        ,"import qualified Selection",if extra then "import SelectionExtra ()" else ""
        ,if package then "import Data.Maybe ()" else "","{{CELL_IMPORTS}}"
        ,"__tidepoolInEffectRow :: Eff '[] value -> Eff '[] value"
        ,"__tidepoolInEffectRow = id","{{CELL_DECLS}}"
        ,"__tidepool_cell_check :: Eff '[] ()"
        ,"__tidepool_cell_check = do { {{CELL_BODY}} ; pure () }"]
  let completeRoot = work </> "complete-module"
  createDirectory completeRoot
  BS.writeFile (completeRoot </> "Selection.hs") support
  BS.writeFile (completeRoot </> "SelectionEvidence.hs") evidence
  original <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty CertifyHomeProductsCompile
    Nothing (completeRoot </> "Selection.hs") [completeRoot] Nothing
  fixture <- capturePreparedFixture completeRoot original
  [encoded] <- pure [moduleProductBytes row | row <- certifiedOriginalProducts (capturedCertifiedProducts fixture)
    , ("main","Selection",_,_) <- [moduleProductInput row]]
  TList [TString "TPMOD",TInt 1,TList
    [TList [TString "main",TString "Selection",TBytes wholeIface,TList allGroups]]] <- worldFixtureTerm encoded
  allRows <- traverse readGroup allGroups
  (packet,_) <- writeWorldCellAdmissionPacketWithSources handles work producer profile parcel
    (("Selection.hs",support):("SelectionEvidence.hs",evidence)
      :("SelectionExtra.hs","module SelectionExtra where\n"):generated)
  facts <- newExactInputOwner >>= \owner -> readWorldInputsWithOwner owner packet
  let identity = worldInputsIdentity facts
  directory <- canonicalizePath work
  let runHistory = runHistoryWith (const False)
      runHistoryWith extra = runHistoryChecking extra (const (pure ()))
      runHistoryChecking extra inspect requests = withRootedCompilerEnvironment directory $ withQuietStdout $
          withResidentCompilerScopes [] $ \scopes -> scopes (pure ()) $ \compiler -> do
            ready <- scopedEnsureWorld compiler (ExactInputsRequest identity (CompleteExactInputs packet))
            reference <- case ready of
              ExactInputsReady _ realization _ -> pure realization
              other -> fail ("selection fixture could not acquire its World: " ++ show other)
            let issue package index label statements stageCount executableOffset = do
                  let output = work </> label
                      recipe = WorldCellRecipe (unlines (map fst statements)) (template (extra index) package)
                      planRequest = fixtureWorldPlan facts recipe Nothing (output </> "plan.cbor")
                  createDirectory output
                  planArgs <- decodeWorldArgs [WorldCellPlan planRequest]
                  plan <- (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest planArgs)
                    >=> finishCompletion) runBoundWorldCellPlan
                  let slots = zip [0..] (map snd statements)
                      question = WorldCellPrepareRequest identity reference recipe Nothing plan
                        (BS.replicate 32 9) 17 slots output (output </> "prepared.cbor") [] []
                  args <- decodeWorldArgs [WorldCellPrepare question]
                  warnings <- (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest args)
                    >=> finishCompletion) $ \request -> do
                      completed <- prepareWorldCell request >>= either (fail . ((label ++ " refused: ") ++) . show) pure
                      unless (length completed == stageCount) (fail (label ++ " unexpected stage count"))
                      when (index > 0 && stageCount == 1 && extra index == extra (index-1)) $ do
                        let work = map preparedCompilationPhasePreparationWork completed
                        unless (work == [PhasePreparationWork 0 0 1 0 0]) $
                          fail ("expected one checked driver and no Make preparations for " ++ label ++ " " ++ show work)
                      mapM_ (commitPreparedWorldDependencies request) completed
                      pure (concatMap preparedCompilationWarnings completed)
                  products <- readUnofferedWorldProducts (output </> ("stage-" ++ show executableOffset))
                  case [(coverage,iface,groups)
                        | (coverage,_,TList [TString "main",TString "Selection",TBytes iface,TList groups]) <- products] of
                    [(coverage,iface,groups)] -> do
                      supportRows <- traverse readGroup groups
                      pure ((coverage,iface,supportRows),warnings)
                    _ -> fail (label ++ " lacks its unique support owner")
                hits = "original_raw_cache_hits"
                preparedHits = "original_prepared_cache_hits"
                rows = "original_module_rows_reused"
                projected = "original_support_new_groups"
                prepared = "original_home_prepared_core_groups"
                selected = "original_home_selected_core_groups"
                available = "original_home_available_core_groups"
                encodings = "finalized_package_encoding_attempts"
                captures = "finalized_module_capture_reuses"
                roster = "checked_memo_roster_reuses"
                committed = "world.cell.committed_driver_reused_modules"
                direct = "world.cell.direct_driver_modules"
                extended = "world.cell.extended_driver_sources"
                digests = "world.cell.extended_driver_dependencies"
                resolutions = "world.cell.demand_resolutions"
                rebindings = "world.cell.demand_rebindings"
                prior = "world.cell.prior_source_preparations"
                separateStage (_,PlannedPrologue _) = True
                separateStage (_,PlannedDeclaration _) = True
                separateStage _ = False
                priorSingle = False : [not (any separateStage items) | (_,items,_,_,_) <- requests]
            results <- forM (zip3 [0 :: Int ..] priorSingle requests) $ \(index,singleBefore,(label,statements,expectedHits,newGroups,expectedRows)) -> do
              let executableOffset = length (takeWhile separateStage statements)
                  stageCount = 1 + length (filter separateStage statements)
                  hasPrologue = case statements of
                    (_,PlannedPrologue _):_ -> True
                    _ -> False
              (result,counts,diagnostics) <- captureDiagnosticsWithCounters
                [(hits,stageCount),(rows,stageCount),(projected,4),(roster,stageCount),(prior,1),(committed,stageCount)
                ,(prepared,4),(selected,4),(available,stageCount)
                ,(encodings,4*stageCount),(captures,4*stageCount),(preparedHits,stageCount)
                ,(direct,stageCount),(extended,stageCount),(digests,stageCount)
                ,(resolutions,stageCount),(rebindings,2*stageCount)]
                (issue False index label statements stageCount executableOffset)
              let stageCounter offset counter = case capturedDiagnosticCounterValues counts counter of
                    Just values | length values == stageCount, value:_ <- drop offset values -> Just value
                    _ -> Nothing
              let sameSupport = index > 0 && extra index == extra (index - 1)
              when (stageCount == 1 && (not sameSupport || singleBefore)) $
                unless (capturedDiagnosticCounterValues counts extended == Just (if sameSupport then [1] else [])
                    && capturedDiagnosticCounterValues counts digests == Just (if sameSupport then [2] else [])) $
                  fail ("unexpected World driver evidence extension for " ++ label)
              when (stageCount == 1 && sameSupport) $
                unless (stageCounter 0 direct == Just 2 && stageCounter 0 resolutions == Just 1
                    && capturedDiagnosticCounterValues counts rebindings == Just []) $
                  fail ("warm HOME preparation repeated driver demand for " ++ label)
              when (index == 0 || extra index && not sameSupport) $
                unless (capturedDiagnosticCounterValues counts direct == Just []) $
                  fail ("incomplete HOME roster bypassed Make for " ++ label)
              case capturedDiagnosticCounterValues counts committed of
                Just [] | not sameSupport -> pure ()
                Just [n] | sameSupport && n >= 2 -> pure ()
                other -> fail ("unexpected committed driver support for " ++ label ++ ": " ++ show other)
              -- Both Selection and its validation-only import retain their
              -- finalized captures. Only the new scaffold needs encoding.
              when (stageCount == 1 && sameSupport && not (extra index)) $ do
                let totals = (sum <$> capturedDiagnosticCounterValues counts encodings,
                              sum <$> capturedDiagnosticCounterValues counts captures)
                unless (totals == (Just 1,Just 2)) $
                  fail ("unexpected warm HOME encodings and captures for " ++ label ++ " " ++ show totals)
              case stageCounter 0 roster of
                Just 0 | index == 0 -> pure ()
                Just n | index > 0 && n > 0 -> pure ()
                other -> fail ("unexpected checked HOME roster reuse for " ++ label ++ ": " ++ show other)
              -- Replaying the same input shares both support and scaffold
              -- rows. A different expression can still share exact support.
              let totals name = case capturedDiagnosticCounterValues counts name of
                    Just [] -> Just []
                    Just values -> Just [sum values]
                    Nothing -> Nothing
              -- The independent NOINLINE declarations in Selection each
              -- require exactly one Core group. Check physical preparation
              -- separately from retained projection and artifact coverage.
              let ((coverage,_,groups),_) = result
                  size name = sum <$> capturedDiagnosticCounterValues counts name
                  -- Each trailing stage here is a declaration reaching laterOnly.
                  trailingGroups = stageCount - executableOffset - 1
                  checkWork = coverage == SelectedWorldGroups
                      && size selected == Just (fromIntegral (length groups + trailingGroups))
                      && size prepared == Just (sum newGroups)
                      && size available > size selected
              unless (checkWork && stageCounter executableOffset hits == Just expectedHits
                  && (expectedRows == 0 || stageCounter executableOffset preparedHits == Just 1)
                  && (stageCount > 1 || stageCounter executableOffset rows == Just expectedRows)
                  && (not hasPrologue || capturedDiagnosticCounterValues counts prior == Just [1])
                  && totals projected == Just newGroups) $ do
                hPutStrLn stderr diagnostics
                fail ("unexpected projection reuse while preparing " ++ label
                  ++ show [(name,capturedDiagnosticCounterValues counts name)
                    | name <- [hits,preparedHits,rows,projected,prepared,selected,available,prior]])
              pure (fst result)
            inspect issue
            pure results
      recompilePrefix issue = do
        let frontend = "world.cell.source_frontends.main:Selection"
            run label = fst <$> issue False 0 label imported 2 1
        ordinary <- run "same-prefix"
        (fresh,counts,diagnostics) <- captureDiagnosticsWithCounters [(frontend,4)] $
          withFixtureEnvironment "TIDEPOOL_DISABLE_SOURCE_REUSE" "1" (run "fresh-prefix")
        unless (ordinary == fresh && (sum <$> capturedDiagnosticCounterValues counts frontend) == Just 1) $ do
          hPutStrLn stderr diagnostics
          fail ("recompiled prefix lost its source receipt or skipped Make: " ++ show (ordinary == fresh,capturedDiagnosticCounterValues counts frontend))
      checkDiagnostics issueWithPackage = do
        let issue = issueWithPackage False
            warning = [("let answer = case Selection.supportEntry True of { True -> True }",PlannedBind 41)]
            bad = [("let answer = Selection.supportEntry (Just True)",PlannedBind 41)]
            forced action = withFixtureEnvironment "TIDEPOOL_DISABLE_SOURCE_REUSE" "1" action
            reject index label expected = do
              let counter = "world.cell.direct_driver_modules"
              (outcome,counts,_) <- captureDiagnosticsWithCounters [(counter,1)] (try (issue index label bad 1 0))
              unless (capturedDiagnosticCounterValues counts counter == Just expected) $
                fail ("unexpected driver for " ++ label)
              case outcome of
                Left failure | Just diagnostics <- sourceFailureDiagnostics failure
                  , any (isJust . dFile) diagnostics -> pure diagnostics
                Left failure -> throwIO failure
                Right _ -> fail ("accepted invalid target " ++ label)
        coldErrors <- forced (reject 0 "cold-invalid" [])
        warmErrors <- reject 1 "direct-invalid" [2]
        unless (coldErrors == warmErrors) (fail ("driver diagnostics changed " ++ show (coldErrors,warmErrors)))
        (_,coldWarnings) <- forced (issue 0 "cold-warning" warning 1 0)
        (_,warmWarnings) <- issue 1 "direct-warning" warning 1 0
        unless (any (isJust . dFile) coldWarnings && coldWarnings == warmWarnings) $
          fail ("driver warnings changed " ++ show (coldWarnings,warmWarnings))
        -- An added package import preserves the HOME closure but changes
        -- the resolution and package rows. The next identical use can share.
        let changed label expected = do
              let extended = "world.cell.extended_driver_sources"
                  direct = "world.cell.direct_driver_modules"
              (_,counts,_) <- captureDiagnosticsWithCounters [(extended,1),(direct,1)]
                (issueWithPackage True 1 label [entry] 1 0)
              unless (capturedDiagnosticCounterValues counts direct == Just [2]
                  && capturedDiagnosticCounterValues counts extended == Just expected)
                (fail ("package change reused a different World dependency layout for " ++ label))
        changed "new-package" []
        changed "same-package" [1]
      entry = ("let answer = Selection.supportEntry True",PlannedBind 41)
      repeatEntry = ("let second = Selection.supportEntry False",PlannedBind 42)
      sibling = ("let otherAnswer = Selection.independent False",PlannedBind 42)
      both = ("let paired = Selection.supportEntry (Selection.independent False)",PlannedBind 41)
      earlier = ("beforeSelection :: Bool\nbeforeSelection = True",PlannedDeclaration 40)
      later = ("afterSelection :: Bool\nafterSelection = Selection.laterOnly True False",PlannedDeclaration 43)
      imported = [("import qualified Selection as Prior",PlannedPrologue 40)
        ,("let answer = Prior.supportEntry True",PlannedBind 41)
        ,("let otherAnswer = Prior.independent False",PlannedBind 42)]
  -- The same source is reached through a new group and a prior group
  -- after a declaration boundary. Only the new group belongs in the pack.
  let checkStaged issue = do
        let label = "staged-extensions"
            marker = ("data Separator = Separator", PlannedDeclaration 42)
            another = ("let newer = Selection.supportEntry (Selection.viaLeaf False)",PlannedBind 43)
            groups stage = do
              products <- readUnofferedWorldProducts (work </> label </> ("stage-" ++ show stage))
              forM [(coverage,body)
                  | (coverage,_,TList [TString "main",TString "Selection",_,TList issued]) <- products
                  , body <- issued] $ \(coverage,body) -> do
                (ordinal,binders,_) <- readGroup body
                pure (coverage,ordinal,binders)
        _ <- issue False 0 label [entry,marker,another] 3 0
        history@(initial:_) <- traverse groups [0..2 :: Int]
        let demand = map (sort . concatMap (\(_,_,names) -> names)) history
            ordinals = [ordinal | (_,ordinal,_) <- concat history]
        unless (demand == [["supportEntry","supportLeaf"],[],["viaLeaf"]]
            && all (\(coverage,_,_) -> coverage == SelectedWorldGroups) (concat history)
            && length (nub ordinals) == 3) $
          fail ("staged HOME emission differs from first demand: " ++ show history)
        let receipts = work </> label </> "observations"
        createDirectory receipts
        observed <- readCertificateCodecFacts receipts (work </> label </> "stage-2" </> "certified-products.cbor")
        forM_ ["supportEntry","supportLeaf"] $ \name ->
          unless (or [symbolOccurrence binder == name && fromIntegral ordinal == previous
            | CodecSourceOwner "main" "Selection" _ ordinal binder <- codecCertificateOwners observed
            , (_,previous,[issued]) <- initial, issued == name]) $
              fail ("later stage lost an inherited group coordinate for " ++ T.unpack name)
  [] <- runHistoryChecking (const False) checkStaged []
  [beforeLater] <- runHistory [("trailing",[entry,sibling,later],0,[4],0)]
  [separate] <- runHistory [("disjoint-items",[entry,sibling],0,[3],0)]
  -- The import stage checks Selection. Its consumer uses the prior source
  -- capture. A later direct demand must promote and retain that checked body.
  [afterImport,afterPrologue,demanded,again] <- runHistoryChecking (const False) recompilePrefix
    [("imported-items",imported,0,[3],0)
    ,("same-after-import",[entry],1,[0],0)
    ,("direct-demand",[("let late = Selection.laterOnly True False",PlannedBind 41)],0,[1],0)
    ,("repeat-demand",[("let again = Selection.laterOnly False True",PlannedBind 41)],1,[0],1)]
  unless (demanded == again) (fail "promoted HOME support changed between direct demands")
  [afterDeclaration] <- runHistory [("declared-items",[earlier,entry,sibling],0,[3],0)]
  unless (afterDeclaration == separate && beforeLater == separate)
    (fail "declaration stages changed an unrelated executable demand")
  [first,replayed,repeated,joint,otherOnly,expanded,rechecked,afterExpansion] <- runHistoryChecking (const False) checkDiagnostics
    [("first",[entry],0,[2],0),("direct-replay",[entry],1,[0],2),("repeat",[repeatEntry],1,[0],1)
    ,("grow",[both],0,[1],0),("later",[sibling],1,[0],0)
    ,("expanded",[entry,sibling,later],1,[1],0),("repeat-expanded",[entry,sibling,later],1,[0],0)
    ,("after-expansion",[entry],1,[0],1)]
  [reverseFirst,reverseJoint,reverseOther] <- runHistoryWith (== 1)
    [("reverse",[sibling],0,[1],0),("reverse-grow",[both],0,[2],0),("reverse-later",[entry],1,[0],0)]
  coldProducts <- readUnofferedWorldProducts (work </> "first" </> "stage-0")
  warmProducts <- readUnofferedWorldProducts (work </> "direct-replay" </> "stage-0")
  -- Extending a later declaration must leave the early executable support
  -- unchanged and reusable by a subsequent narrow request.
  afterProducts <- readUnofferedWorldProducts (work </> "after-expansion" </> "stage-0")
  unless (coldProducts == afterProducts) (fail "narrowing HOME demand changed an earlier cell's rows")
  let dependencies label = BS.readFile (work </> label </> "stage-0" </> "dependencies.cbor")
  coldDependencies <- dependencies "first"
  warmDependencies <- dependencies "direct-replay"
  unless (coldDependencies == warmDependencies) $
    fail "extended World driver changed the dependency base, insertion order or target evidence"
  unless (coldProducts == warmProducts && first == replayed) $
    fail "the direct driver changed a module payload relative to cold Make"
  unless (beforeLater == expanded && beforeLater == rechecked && first == repeated && first == afterExpansion && first == reverseOther
      && otherOnly == reverseFirst && joint == reverseJoint && joint == separate && joint == afterImport && first == afterPrologue)
    (fail "HOME selection changed with demand order or worker history")
  let (_,_,reached) = first
      (_,_,paired) = joint
      (_,_,other) = otherOnly
  unless (any (\(_,names,_) -> "laterOnly" `elem` names) allRows
      && all (\(coverage,iface,_) -> coverage == SelectedWorldGroups && iface == wholeIface)
        [first,joint,otherOnly,separate])
    (fail "single-stage and multi-stage World products lost their coverage or defining interface")
  -- A selected row must be byte-identical to the corresponding full row,
  -- including the ordinal, after growth, narrowing and a compiler restart.
  unless (sort paired == sort (reached ++ other))
    (fail "HOME selection growth relabeled an existing component")
  let check names actual = do
        let wanted = [row | row@(_,binders,_) <- allRows, any (`elem` names) binders]
            ordinals = [ordinal | (ordinal,_,_) <- actual]
        unless (sort (concat [binders | (_,binders,_) <- actual]) == sort names
            && length (nub ordinals) == length names && sort actual == sort wanted)
          (fail ("selected HOME groups differ from complete definitions for "
            ++ show names ++ "; actual=" ++ show [(n,bs) | (n,bs,_) <- actual]
            ++ "; available=" ++ show [(n,bs) | (n,bs,_) <- allRows]))
  check ["supportEntry","supportLeaf"] reached
  check ["independent"] other
  check ["supportEntry","supportLeaf","independent"] paired
  let (_,_,promoted) = demanded
  check ["laterOnly"] promoted
  forM_ ["trailing","expanded","repeat-expanded"] $ \label -> do
    -- Stage directories use the input statement offset. The two leading
    -- bindings share one executable stage before this declaration.
    issued <- readUnofferedWorldProducts (work </> label </> "stage-2")
    case [(coverage,iface,rows) | (coverage,_,TList [TString "main",TString "Selection",TBytes iface,TList rows]) <- issued] of
      [(SelectedWorldGroups,iface,rows)] | iface == wholeIface ->
        traverse readGroup rows >>= check ["laterOnly"]
      _ -> fail ("trailing declaration lost its distinct HOME group for " ++ label)
  privateWorldDrivers facts directory packet [body | (_,_,body) <- reached]
  where
    readGroup (TBytes bytes) = case deserialiseFromBytes decodeTerm (BL.fromStrict bytes) of
      Right (rest,TList (TString "TPGRP":TInt 2:TInt ordinal:TList binders:_))
        | BL.null rest -> pure (ordinal,
            [name | TList [TString "main",TString "Selection",TString "value",TString name,_] <- binders],bytes)
      _ -> fail "invalid projected group in World selection fixture"
    readGroup _ = fail "World selection fixture expected a sealed group payload"

-- The resident driver is executable code only. Change a binding on the same
-- compiler while preserving Selection's independently checked support rows.
privateWorldDrivers :: WorldInputFacts -> FilePath -> FilePath -> [BS.ByteString] -> IO ()
privateWorldDrivers facts directory packet expected =
  withRootedCompilerEnvironment directory $ withQuietStdout $
    withResidentCompilerScopes [] $ \scopes -> scopes (pure ()) $ \compiler -> do
      let identity = worldInputsIdentity facts
      ExactInputsReady _ reference _ <- scopedEnsureWorld compiler
        (ExactInputsRequest identity (CompleteExactInputs packet))
      let header = unlines
            ["{-# LANGUAGE DataKinds, NamedDefaults, FlexibleContexts #-}", "{{CELL_PRAGMAS}}"
            ,"module CellCheck where", "import Prelude", "import Control.Monad.Freer (Eff)"
            ,"import qualified Selection", "{{CELL_IMPORTS}}"]
          requestFor label recipe slots = do
            let output = directory </> label
            createDirectory output
            planArgs <- decodeWorldArgs [WorldCellPlan
              (fixtureWorldPlan facts recipe Nothing (output </> "plan.cbor"))]
            plan <- (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest planArgs)
              >=> finishCompletion) runBoundWorldCellPlan
            let question = WorldCellPrepareRequest identity reference recipe Nothing plan
                  (BS.replicate 32 9) 17 (zip [0..] slots)
                  output (output </> "prepared.cbor") [] []
            args <- decodeWorldArgs [WorldCellPrepare question]
            pure (question,args)
          prepare label statements slots = do
            (question,args) <- requestFor label (ResidentWorldCell (unlines statements) header "'[]") slots
            let output = worldCellPrepareDirectory question
                stage = output </> "stage-0"
                driver = "world.cell.private_drivers"
            (preparation,counts,_) <- captureDiagnosticsWithCounters [(driver,1)] $
              (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest args)
                >=> finishCompletion) $ \request -> do
                  [completed] <- prepareWorldCell request >>= either (fail . show) pure
                  commitPreparedWorldDependencies request completed
                  pure (preparedCompilationPhasePreparationWork completed)
            unless (capturedDiagnosticCounterValues counts driver == Just [1]) $
              fail ("expected one interface-free driver for " ++ label)
            TList [TString "TPCWSOURCE8",_,_,_,_,TList [TString path,TBytes source],_,_,_,_,_,_] <-
              readCodecTerm (stage </> "world-source.cbor")
            TList [TString "TPCWPREP12",_,_,_,_,TBytes observations,_,_,_] <-
              readCodecTerm (worldCellPrepareOutput question)
            TList [TString "TPCELLOBSERVATIONS",TInt 3,TList [_,_,TString checkedText,_,_]] <-
              worldFixtureTerm observations
            let body = TE.encodeUtf8 checkedText
            written <- doesFileExist (output </> T.unpack path)
            unless (not written && SHA.hash body == source) (fail "private stage wrote or changed its checked source")
            TList [TString "TPCERT",TInt version,TList
              (TString "segment-originals-manifest":_:TList []:_:_:
                TList [TString "tidepool-ghc-finalized-module-v2",_,TList finalized,_]:_)] <-
              readCodecTerm (stage </> "certified-products.cbor")
            let owners = [name | TList (TString "main":TString name:_) <- finalized]
                seals = [sha | TList (_:_:TString sha:_) <- finalized]
            unless (elem "Selection" owners && notElem (T.pack (digest body)) seals) $
              fail ("private driver changed the finalized support: " ++ show owners)
            products <- readUnofferedWorldProducts stage
            pure (output,preparation,version,owners,products,source)
          issue label value generation = do
            (output,preparation,version,owners,products,source) <- prepare label
              ["let answer = Selection.supportEntry " ++ show value
              ,"(pure answer :: Eff '[] Bool)","answer"]
              [PlannedBind generation,PlannedExpression,PlannedExpression]
            unless (version == 16
                && [groups | (SelectedWorldGroups,_,TList [TString "main",TString "Selection",_,TList groups]) <- products]
                     == [map TBytes expected] && length products == 1) $
              fail ("private driver escaped into finalized or native support: " ++ show owners)
            [binding,_] <- forM [0,1] $ \ordinal -> do
              let child = output </> ("item-" ++ show ordinal)
              TList [TString "TPCWPRIVATE2",_,_,_,TInt i,slot,_,_,_,TList [_,TString owner,_,_,_]
                ,TList [TBytes checked,TBytes program,TList orphans,TList families,TList instances],_,TList files] <-
                  readCodecTerm (child </> "world-item.cbor")
              let evidence = TList [TString "main",TString "SelectionEvidence"]
              unless ([() | TList [ownerKey,TList [_,_],TList [_]] <- instances, ownerKey == evidence] == [()]) $
                fail "private entry lost visible HOME dictionary or family identities"
              unless (evidence `elem` orphans && evidence `elem` families) $
                fail "private entry lost transitive orphan or family-instance owners"
              issuedFiles <- forM files $ \entry -> do
                TList [TString name,TBytes digestBytes] <- pure entry
                bytes <- BS.readFile (child </> T.unpack name)
                unless (SHA.hash bytes == digestBytes) (fail "private item file differs from its receipt")
                pure (name,digestBytes)
              let names = map fst issuedFiles
              [digestBytes] <- pure [sha | (name,sha) <- issuedFiles, T.isSuffixOf ".prepared.cbor" name]
              unless (i == ordinal && checked == source && digestBytes == program
                  && notElem owner owners && slot == (if i == 0 then TInt (fromIntegral generation) else TNull)
                  && all (\name -> elem name names == (i == 0))
                    ["value.hi","value.hi.packages","value.hi.requirements"]) $
                fail "private entry lost its source, program or value evidence"
              pure program
            TList [TString "TPCWDISCARD2",_,_,_,TInt 2,TNull,_,_,_,_] <-
              readCodecTerm (output </> "item-2" </> "world-item.cbor")
            pure (preparation,products,source,binding)
      -- A deployment declaration cannot escape through a private expression.
      -- The rejected request leaves the same worker usable for the next cell.
      let localRow = ResidentWorldCell "x <- pure (0 :: Int)"
            (header ++ "type ActorEffects = '[]\n") "ActorEffects"
      (rejected,arguments) <- requestFor "private-local-row" localRow [PlannedBind 41]
      refused <- try ((withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest arguments)
        >=> finishCompletion) prepareWorldCell)
      case refused of
        Left (SourceDiagnostics [Diag (Just _) DiagError message])
          | all (`isInfixOf` message) ["resident", "ActorEffects", "import"] -> pure ()
        Left reason -> fail ("unexpected private declaration rejection: " ++ show reason)
        Right _ -> fail "a local effect row did not produce a source diagnostic"
      written <- doesFileExist (worldCellPrepareOutput rejected)
      when written (fail "a refused private environment published a cell result")
      (_,cold,source,program) <- issue "private-first" True 42
      (preparation,warm,nextSource,nextProgram) <- issue "private-next" False 43
      unless (preparation == PhasePreparationWork 0 0 1 0 0) $
        fail ("warm private driver repeated support preparation: " ++ show preparation)
      unless (cold == warm && source /= nextSource && program /= nextProgram) $
        fail "private driver changed shared support or reused a stale source or program"
      (output,_,version,_,products,_) <- prepare "private-check-only"
        ["Selection.supportEntry True"] [PlannedExpression]
      unless (version == 14 && null products) $
        fail "checked-only private driver issued native products"
      let checked = output </> "item-0"
      ["world-item.cbor"] <- listDirectory checked
      TList [TString "TPCWDISCARD2",_,_,_,TInt 0,TNull,_,_,_,_] <-
        readCodecTerm (checked </> "world-item.cbor")
      pure ()

assertPureDiscardReceipt :: FilePath -> Int -> IO ()
assertPureDiscardReceipt child ordinal = do
  names <- listDirectory child
  unless (names == ["world-item.cbor"]) (fail ("pure observation emitted extra products: " ++ show names))
  bytes <- BS.readFile (child </> "world-item.cbor")
  case deserialiseFromBytes decodeTerm (BL.fromStrict bytes) of
    Right (remaining,TList [TString "TPCWDISCARD1",_,_,_,TInt index,TNull,TString _,TBytes _,TString _,TList _])
      | BL.null remaining, index == ordinal -> pure ()
    _ -> fail "pure observation lost its ordered checked-only receipt"

worldCellAdmissionParse :: IO ()
worldCellAdmissionParse = withCapturedWorldContext $ \handles work producer profile contextParcel _scopePath -> do
    let collisionModule = BS8.unlines ["module WorldObservationNames where"
          ,"observation0_unit, observation1, observation3_unit, __tidepool_segment_probe_1 :: Int"
          ,"observation0_unit = 0", "observation1 = 1", "observation3_unit = 3", "__tidepool_segment_probe_1 = 9"]
    generatedRoot <- lookupEnv "TIDEPOOL_TEST_EFFECTS_DIR" >>= maybe
      (fail "missing declared generated effects source resource") pure
    generated <- captureWorldSourceFiles generatedRoot generatedRoot
    (packetPath,_primary) <- writeWorldCellAdmissionPacketWithSources handles work producer profile contextParcel
      ([("WorldObservationNames.hs",collisionModule)
      ,("WorldCancellationNames.hs","module WorldCancellationNames where\ncancellationName :: Int\ncancellationName = 1\n")]
        ++ generated)
    owner <- newExactInputOwner
    facts <- readWorldInputsWithOwner owner packetPath
    let identity = worldInputsIdentity facts
    worldDirectory <- canonicalizePath work
    withRootedCompilerEnvironment worldDirectory $ do
      let requestedCounters =
            [("world.cell.source_frontends.main:" ++ name,1) | name <- ["CacheEntry","CacheEven","CacheOdd"]]
            ++ [("world.cell.source_frontends.main:WorldCancellationNames",3)
              ,("world.cell.admission_parses",32)
              -- Recovery has a separate finite observation budget for this
              -- fixed staged fixture; overflow refuses incomplete evidence.
              ,("world.cell.prior_source_preparations",256)]
      (outcome,counterEvidence,diagnostics) <- withQuietStdout $ captureDiagnosticsWithCounters requestedCounters $
        withResidentCompilerScopes [] $ \runScope -> do
          admission <- runScope (pure ()) $ \compiler -> do
            ready <- scopedEnsureWorld compiler (ExactInputsRequest identity (CompleteExactInputs packetPath))
            reference <- case ready of
              ExactInputsReady _ realization _ -> pure realization
              other -> fail ("real preparation could not acquire its captured world: " ++ show other)
            -- The component template uses session/dialect.rs:EVAL_PRAGMAS.
            -- Its explicit Prelude import supplies this small template's
            -- lexical base under the shipped NoImplicitPrelude dialect.
            let template = unlines
                  ["{-# LANGUAGE NoImplicitPrelude, OverloadedStrings, DataKinds, TypeOperators, FlexibleContexts, FlexibleInstances, UndecidableInstances, GADTs, KindSignatures, RankNTypes, PartialTypeSignatures, ScopedTypeVariables, ExtendedDefaultRules, LambdaCase, TupleSections, MultiWayIf, RecordWildCards, NamedFieldPuns, ViewPatterns, BangPatterns, TypeApplications, BlockArguments, NumericUnderscores, MultilineStrings, DeriveFunctor, DeriveFoldable, DeriveTraversable, DeriveGeneric, DeriveAnyClass, StandaloneDeriving, QuasiQuotes, DuplicateRecordFields, OverloadedRecordDot, OverloadedLabels #-}"
                  ,"{{CELL_PRAGMAS}}","module CellCheck where"
                  ,"import Prelude","import Control.Monad.Freer (Eff)","{{CELL_IMPORTS}}"
                  ,"__tidepoolInEffectRow :: Eff '[] value -> Eff '[] value"
                  ,"__tidepoolInEffectRow = id"
                  ,"{{CELL_DECLS}}"
                  ,"__tidepool_cell_check :: Eff '[] ()"
                  ,"__tidepool_cell_check = do { {{CELL_BODY}} ; pure () }"]
                -- The offer replay needs a real source owner in its single
                -- executable stage. Package imports alone issue no source proof.
                offerTemplate = T.unpack (T.replace "{{CELL_IMPORTS}}"
                  "import qualified WorldObservationNames\n{{CELL_IMPORTS}}" (T.pack template))
                recipe = WorldCellRecipe "let answer = WorldObservationNames.observation1" offerTemplate
                planOut = work </> "cell-plan.cbor"
                planRequest = fixtureWorldPlan facts recipe Nothing planOut
            planArgs <- decodeWorldArgs [WorldCellPlan planRequest]
            planBytes <- (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest planArgs) >=> finishCompletion) $ \request ->
              runBoundWorldCellPlan request
            let privateRecipe = ResidentWorldCell "let privateValue = (1 :: Int) -- λ" (unlines
                  ["{-# LANGUAGE DataKinds, NamedDefaults #-}", "{{CELL_PRAGMAS}}"
                  ,"module CellCheck where","import Prelude","import Control.Monad.Freer (Eff)"
                  ,"{{CELL_IMPORTS}}"]) "'[]"
                privateDirectory = work </> "resident-expression"
            privateArgs <- decodeWorldArgs [WorldCellPlan planRequest {worldCellPlanRecipe=privateRecipe}]
            privatePlan <- (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest privateArgs) >=> finishCompletion)
              runBoundWorldCellPlan
            let privatePrepare = WorldCellPrepareRequest identity reference privateRecipe Nothing privatePlan
                  (BS.replicate 32 11) 17 [(0,PlannedBind 1)] privateDirectory (work </> "resident-expression.cbor") [] []
            privatePrepareArgs <- decodeWorldArgs [WorldCellPrepare privatePrepare]
            (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest privatePrepareArgs) >=> finishCompletion) $ \request -> do
              admitted <- boundWorldCellPreparation request >>= either (fail . show) pure
              stage <- scopedPrepareWorldCellStage compiler admitted >>= maybe
                (fail "resident expression lost its stage") pure
              let path = heldWorldCellStagePath stage
              exists <- doesFileExist path
              when exists (fail "private expression wrote a generated source file")
              -- An obstructed scratch coordinate cannot contribute to the program.
              createDirectoryIfMissing True path
              completed <- prepareWorldCell request >>= either (fail . show) pure
              unless (length completed == 1) (fail "private expression lost its completed stage")
              TList [TString "PrivateBind",TList [_,_,_,_]] <-
                readCodecTerm (privateDirectory </> "item-0" </> "turn.cbor")
              mapM_ (commitPreparedWorldDependencies request) completed
            -- Expression planning needs no reserved value names or generations.
            -- Unused imports do not require a separate compiler name query.
            let nameRecipe = recipe {worldCellTemplate=template,worldCellSource=unlines
                  ["import WorldObservationNames", "(1 :: Int)"
                  ,"let observation3 = (2 :: Int)", "(3 :: Int)"]}
                namesQuestion = planRequest {worldCellPlanRecipe=nameRecipe}
                issueNames = do
                  args <- decodeWorldArgs [WorldCellPlan namesQuestion]
                  (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest args) >=> finishCompletion) runBoundWorldCellPlan
            ((namesBytes,repeatedNames),planningLog) <- captureDiagnostics $ (,) <$> issueNames <*> issueNames
            hPutStrLn stderr planningLog
            unless (counterValues "world.cell.plan_parses" planningLog == [1,1]
                && null (counterValues "world.cell.source_frontends.main:WorldObservationNames" planningLog))
              (fail "expression planning compiled an imported module")
            unless (namesBytes == repeatedNames) (fail "same held expression plan changed its parser facts")
            assertLogicalWorldCellPlanReceipt namesBytes
            let nameSlots = [(0,PlannedPrologue 91),(1,PlannedExpression)
                  ,(2,PlannedBind 93),(3,PlannedExpression)]
                namesPrepare = WorldCellPrepareRequest identity reference nameRecipe Nothing namesBytes
                  (BS.replicate 32 8) 17 nameSlots (work </> "expression-names") (work </> "expression-names.cbor") [] []
            grant <- either fail pure (compilerExecutionGrant 2)
            (withCompilerExecutor (const (pure ())) grant >=> finishCompletion) $ \executor -> do
              let wrong = namesPrepare {worldCellPrepareSlots=[(ordinal,case slot of
                    PlannedExpression -> PlannedBind 92
                    _ -> slot) | (ordinal,slot) <- nameSlots]}
              invalid <- scopedValidateWorldCell compiler grant executor wrong
              unless (either (== WorldCellCorrupt) (const False) invalid)
                (fail "receiving World accepted a value slot for an expression")
              foreignAdmission <- scopedValidateWorldCell compiler grant executor
                namesPrepare {worldCellPrepareRealization=reference ++ "0"}
              unless (either (== WorldCellUnavailable) (const False) foreignAdmission)
                (fail "same logical World accepted a foreign realization's plan")
              let changedRecipe = namesPrepare {worldCellPrepareRecipe=nameRecipe
                    {worldCellSource=worldCellSource nameRecipe ++ "\n-- changed recipe bytes\n"}}
              (changed,changedLog) <- captureDiagnostics $
                scopedValidateWorldCell compiler grant executor changedRecipe
              hPutStrLn stderr changedLog
              unless (either (== WorldCellCorrupt) (const False) changed
                  && counterValues "world.cell.admission_parses" changedLog == [1])
                (fail "reparsed plan accepted changed recipe bytes with its original receipt and valid slots")
              (valid,reuseLog) <- captureDiagnostics $
                scopedValidateWorldCell compiler grant executor namesPrepare
              hPutStrLn stderr reuseLog
              unless (either (const False) (const True) valid
                  && counterValues "world.cell.admission_parses" reuseLog == [1])
                (fail "unchanged expression slots failed reparsing after refused slot validation")
              (repeated,repeatLog) <- captureDiagnostics $
                scopedValidateWorldCell compiler grant executor namesPrepare
              hPutStrLn stderr repeatLog
              unless (either (const False) (const True) repeated
                  && counterValues "world.cell.admission_parses" repeatLog == [1])
                (fail "authenticated receipt failed repeat preparation")
              wrongWorld <- scopedValidateWorldCell compiler grant executor
                namesPrepare {worldCellPrepareIdentity=identity ++ "0"}
              unless (either (== WorldCellUnavailable) (const False) wrongWorld)
                (fail "preparation accepted a different World identity")
            -- Same empty-row expression adapter as resident_cell_check_template
            -- and TypedSegmentCases: classification requires the local class operation.
            let expressionAdapter = unlines
                  ["class TidepoolCellPure value"
                  ,"instance {-# OVERLAPPABLE #-} TidepoolCellPure value"
                  ,"instance {-# OVERLAPPING #-} TidepoolWorkbenchTypeError.Unsatisfiable ('TidepoolWorkbenchTypeError.Text \"native IO actions cannot run in notebook cells\") => TidepoolCellPure (IO value)"
                  ,"instance {-# OVERLAPPING #-} TidepoolWorkbenchTypeError.Unsatisfiable ('TidepoolWorkbenchTypeError.Text \"an Eff action must use the current workbench effect row\") => TidepoolCellPure (Eff effects value)"
                  ,"class TidepoolCellExpression value where { __tidepoolCellExpression :: value -> Eff '[] () }"
                  ,"instance {-# OVERLAPPING #-} (effects ~ '[]) => TidepoolCellExpression (Eff effects value) where { __tidepoolCellExpression action = action >> pure () }"
                  ,"instance {-# OVERLAPPABLE #-} TidepoolCellPure value => TidepoolCellExpression value where { __tidepoolCellExpression _ = pure () }"]
                renderedTemplate = T.replace "{{CELL_DECLS}}" (T.pack expressionAdapter <> "{{CELL_DECLS}}")
                  (T.replace "{{CELL_IMPORTS}}"
                    "import WorldObservationNames\nimport qualified GHC.TypeError as TidepoolWorkbenchTypeError\n{{CELL_IMPORTS}}" (T.pack template))
                renderedRecipe = recipe {worldCellTemplate=T.unpack renderedTemplate
                  ,worldCellSource="(let bottom = bottom in bottom :: Int)\n(pure (let bottom = bottom in bottom :: Int) :: Eff '[] Int)\n(let __tidepool_segment_probe_2 = (3 :: Int) in __tidepool_segment_probe_2)"}
                renderedQuestion = planRequest {worldCellPlanRecipe=renderedRecipe}
            renderedArgs <- decodeWorldArgs [WorldCellPlan renderedQuestion]
            renderedBytes <- (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest renderedArgs) >=> finishCompletion)
              runBoundWorldCellPlan
            assertLogicalWorldCellPlanReceipt renderedBytes
            let renderedPrepare = WorldCellPrepareRequest identity reference renderedRecipe Nothing renderedBytes
                  (BS.replicate 32 10) 17
                  [(ordinal,PlannedExpression) | ordinal <- [0..2]]
                  (work </> "rendered-expression-names") (work </> "rendered-expression-names.cbor") [] []
            renderedPrepareArgs <- decodeWorldArgs [WorldCellPrepare renderedPrepare]
            (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest renderedPrepareArgs) >=> finishCompletion) $ \request -> do
              admitted <- boundWorldCellPreparation request >>= either (fail . show) pure
              stage <- scopedPrepareWorldCellStage compiler admitted >>= maybe
                (fail "expression admission lost its real rendered stage") pure
              issued <- maybe (fail "expression stage has no typed source") pure (heldWorldCellStageTypedSource stage)
              -- Helpers are sealed in the plan and introduced by the parsed
              -- lowering; the pre-lowering source carries only its plan digest.
              let probes = [probe | item <- typedSegmentPlanItems (preparedTypedSegmentPlan issued)
                    , plannedItemOrdinal item `elem` [1,2], ObservationItem probe <- [plannedItemBody item]]
              unless (probes == ["__tidepool_segment_probe_1","__tidepool_segment_probe_2X"])
                (fail ("generated expression helper did not use its deterministic private scope: " ++ show probes))
              -- The actual producer owns typed preparation and certification.
              -- This component control does not execute Rust runtime captures.
              completed <- prepareWorldCell request >>= either (fail . show) pure
              unless (length completed == 1) (fail "three expressions lost their single typed producer stage")
              forM_ [0..2 :: Int] $ \ordinal -> do
                let child = work </> "rendered-expression-names" </> "item-" ++ show ordinal
                if ordinal /= 1 then assertPureDiscardReceipt child ordinal else do
                  bytes <- BS.readFile (child </> "world-item.cbor")
                  case deserialiseFromBytes decodeTerm (BL.fromStrict bytes) of
                    Right (remaining,TList fields@(TString "TPCWITEM3":_))
                      | BL.null remaining,length fields == 13
                      , fields !! 5 == TNull,fields !! 11 == TList [TList [],TList []] -> pure ()
                    _ -> fail "effectful expression lost its native item or retained a generation, binder or capture"
                  forM_ ["value.hi","value.hi.packages","value.hi.requirements"] $ \name -> do
                    exists <- doesFileExist (child </> name)
                    when exists (fail "expression emitted a value interface artifact")
              manifest <- BS.readFile (work </> "rendered-expression-names.cbor")
              case deserialiseFromBytes decodeTerm (BL.fromStrict manifest) of
                Right (remaining,TList [TString "TPCWPREP12",_,_,_
                  ,TList [TString "prepared",TList rows],_,_,_,_])
                  | BL.null remaining,length rows == 3
                  , and [case row of TList [TInt actual,TNull,TBytes _] -> actual == ordinal
                                     _ -> False | (ordinal,row) <- zip [0..] rows] -> pure ()
                _ -> fail "expression completion manifest retained a value generation"
              mapM_ (commitPreparedWorldDependencies request) completed
            slots <- scopedRunGhc compiler $ do
              environment <- getSession
              plan <- liftIO (analyzeOrderedCellWithFlags (hsc_dflags environment)
                (worldCellTemplate recipe) (worldCellSource recipe)) >>= either (liftIO . fail . show) pure
              let items = cellPlanItems plan
              liftIO $ unless (length items == 1
                  && sbKind (cellAnalysisVerdict (head items)) == KBind
                  && length (cellInferenceSegments plan) == 1)
                (fail ("admission fixture is not one executable bind item: items="
                  ++ show (length items)
                  ++ " kinds=" ++ show (map (sbKind . cellAnalysisVerdict) items)
                  ++ " sources=" ++ show (map cellAnalysisSource items)
                  ++ " segments=" ++ show (length (cellInferenceSegments plan))))
              liftIO (pure [(0, PlannedBind 1)])
            let directory = work </> "cell-admission"
                prepareRequest = WorldCellPrepareRequest identity reference recipe Nothing planBytes
                  (BS.replicate 32 7) 17 slots directory (directory </> "prepared.cbor") [] []
            createDirectoryIfMissing True directory
            prepareArgs <- decodeWorldArgs [WorldCellPrepare prepareRequest]
            (validated,displacedLog) <- captureDiagnostics $
              (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest prepareArgs) >=> finishCompletion) $ \request -> do
                validation <- boundWorldCellPreparation request
                forM_ validation $ \admitted -> do
                  unissued <- try (void (scopedCompileWorldCell compiler admitted CheckedEnvironment Set.empty))
                    :: IO (Either InputRejection ())
                  unless (either (\failure -> case failure of CheckedPurposeMismatch -> True; _ -> False)
                      (const False) unissued)
                    (fail "World compiled before its owner issued the current stage")
                  stage <- scopedPrepareWorldCellStage compiler admitted >>= maybe
                    (fail "admitted World lost its first rendered stage") pure
                  again <- scopedPrepareWorldCellStage compiler admitted >>= maybe
                    (fail "repeated World stage lookup consumed the current stage") pure
                  issued <- maybe (fail "executable World stage omitted its typed source") pure
                    (heldWorldCellStageTypedSource stage)
                  repeated <- maybe (fail "repeated World stage lost its typed source") pure
                    (heldWorldCellStageTypedSource again)
                  unless (heldWorldCellStagePath stage == heldWorldCellStagePath again
                      && preparedTypedSegmentSource issued == preparedTypedSegmentSource repeated
                      && preparedTypedSegmentPlan issued == preparedTypedSegmentPlan repeated)
                    (fail "repeated World stage lookup changed its issued rendering")
                  let forbiddenManifest = directory </> "unavailable-module-candidates"
                  forM_
                    [ ("prepared", void (scopedCompileWorldCell compiler admitted
                        (PreparedProducts (Just forbiddenManifest)) Set.empty))
                    , ("segment", void (scopedCompileWorldCell compiler admitted
                        (PreparedSegmentProducts (preparedTypedSegmentPlan issued)
                          (Just forbiddenManifest)) Set.empty))
                    , ("checked", void (scopedCompileWorldCell compiler admitted
                        (CheckedEnvironmentProducts forbiddenManifest) Set.empty))
                    ] $ \(label,compileWithCandidates) -> do
                      refused <- try compileWithCandidates :: IO (Either InputRejection ())
                      unless (either (\failure -> case failure of
                          CheckedPurposeMismatch -> True; _ -> False) (const False) refused)
                        (fail ("World accepted a candidate-bearing " ++ label ++ " selection"))
                  let stagePath = heldWorldCellStagePath stage
                  issuedBytes <- BS.readFile stagePath
                  changed <- (do
                      let modifiedBytes = issuedBytes <> "\nunauthorizedStageValue = ()\n"
                      BS.writeFile stagePath modifiedBytes
                      cached <- scopedPrepareWorldCellStage compiler admitted >>= maybe
                        (fail "cached World rendering disappeared after a file change") pure
                      observedBytes <- BS.readFile stagePath
                      unless (heldWorldCellStagePath cached == stagePath && observedBytes == modifiedBytes)
                        (fail "repeated World stage lookup regenerated its issued file")
                      try (void (scopedCompileWorldCell compiler admitted
                        (PreparedSegmentProducts (preparedTypedSegmentPlan issued) Nothing) Set.empty)))
                    `finally` BS.writeFile stagePath issuedBytes
                    :: IO (Either WorldCellRefusal ())
                  unless (either (\failure -> case failure of WorldCellCorrupt -> True; _ -> False)
                      (const False) changed)
                    (fail "World accepted a source file changed after stage issuance")
                  completions <- prepareWorldCell request >>= either
                    (fail . ("real world preparation refused: " ++) . show) pure
                  completion <- case completions of
                    [value] -> pure value
                    _ -> fail "real world preparation did not emit exactly one compiler completion"
                  output <- BS.readFile (worldCellPrepareOutput prepareRequest)
                  manifest <- BS.readFile (directory </> "stage-0" </> "module-product-manifest.cbor")
                  certificate <- BS.readFile (directory </> "stage-0" </> "certified-products.cbor")
                  case deserialiseFromBytes decodeTerm (BL.fromStrict certificate) of
                    Right (remaining,TList [TString "TPCERT",TInt 17,TList
                      [TString "segment-originals-manifest",TBytes manifestRoot,TList modules,_,_,_,TList
                        [TString "world-unavailable",TBytes base,TBytes domain,TString "unsupported-source-recipe"],_,TList [TInt 7,TBytes _,TList [TList [_,TList [TBytes _,TInt _]]],_,_,_]]])
                      | BL.null remaining,manifestRoot == SHA.hash manifest,base == worldInputsIdentityBytes facts
                      , domain == worldSourceDomainSha256 (worldInputsSources facts) -> do
                          let freshVersions = [version | TList (TString "fresh":_:_:version:_) <- modules]
                          unless (not (null freshVersions) && all (== TNull) freshVersions)
                            (fail "fresh World receipt supplied a derived backing version as an asserted version")
                    _ -> fail "World native certificate lost its actual base/source-domain recipe provenance"
                  itemSha <- case deserialiseFromBytes decodeTerm (BL.fromStrict output) of
                    Right (remaining,TList [TString "TPCWPREP12",_,_,_
                      ,TList [TString "prepared",TList [TList [TInt 0,TInt 1,TBytes sha]]]
                      ,_,TList common,TList [_]
                      ,TList [TList [identity@(TList [TString "exec",TString _]),TList [TInt 0]
                        ,TList [r0,r1,r2,r3,TList [TString _,TInt sourceLen]],TList [],TList [],TList []]]]) | BL.null remaining -> do
                          let refs = [r0,r1,r2,r3]
                          unless (sourceLen == BS.length issuedBytes) (fail "wrong World stage source length")
                          unless (map (\entry -> case entry of
                              TList [TString name,TBytes _] -> T.unpack name
                              _ -> "") refs == map ("stage-0/" ++)
                                ["world-source.cbor","module-product-manifest.cbor","certified-products.cbor","module-product-pack.cbor"])
                            (fail "World stage omitted its exact closed output bundle")
                          forM_ refs $ \entry -> case entry of
                            TList [TString name,TBytes expected] -> do
                              let matching = [value | value@(TList [TString other,_]) <- common, other == name]
                              unless (matching == [entry | name /= "stage-0/module-product-pack.cbor"])
                                (fail "World stage confused semantic and transport files")
                              bytes <- BS.readFile (directory </> T.unpack name)
                              unless (SHA.hash bytes == expected) (fail "World stage output seal changed")
                            _ -> fail "World stage omitted its file reference"
                          source <- BS.readFile (directory </> "stage-0" </> "world-source.cbor")
                          case deserialiseFromBytes decodeTerm (BL.fromStrict source) of
                            Right (tailBytes,TList [TString "TPCWSOURCE8",_,_,_,actualIdentity,_,_,_,_,_,TBytes domain,_])
                              | BL.null tailBytes,actualIdentity == identity
                              , domain == worldSourceDomainSha256 (worldInputsSources facts) -> pure ()
                            _ -> fail "World stage source receipt changed its issued identity"
                          pure sha
                    _ -> fail "real world preparation omitted its exact item and typed segment manifest"
                  let itemDirectory = directory </> "item-0"
                  item <- BS.readFile (itemDirectory </> "world-item.cbor")
                  unless (SHA.hash item == itemSha)
                    (fail "real world item differs from its terminal output manifest")
                  case deserialiseFromBytes decodeTerm (BL.fromStrict item) of
                    Right (remaining,TList fields@(TString "TPCWITEM3":_)) | BL.null remaining,length fields == 13 ->
                      case last fields of
                        TList files -> forM_ files $ \entry -> case entry of
                          TList [TString name,TBytes sha] -> do
                            bytes <- BS.readFile (itemDirectory </> T.unpack name)
                            unless (SHA.hash bytes == sha) (fail "emitted world file differs from its item proof")
                          _ -> fail "real world item omitted an exact file seal"
                        _ -> fail "real world item omitted its captured files"
                    _ -> fail "real world preparation omitted its actual item proof"
                  crossedCommit <- (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest planArgs) >=> finishCompletion) $ \other ->
                    try (commitPreparedWorldDependencies other completion) :: IO (Either InputRejection ())
                  unless (either (\failure -> case failure of CheckedPurposeMismatch -> True; _ -> False)
                      (const False) crossedCommit)
                    (fail "foreign request committed another preparation's pending dependencies")
                  commitPreparedWorldDependencies request completion
                  replay <- try (commitPreparedWorldDependencies request completion) :: IO (Either InputRejection ())
                  unless (either (\failure -> case failure of CheckedPurposeMismatch -> True; _ -> False)
                      (const False) replay)
                    (fail "world dependency commitment replayed after consumption")
                  -- The completed cursor cannot compile a replay, even while
                  -- the request's own phase and executor remain open.
                  replayCompile <- try (void (scopedCompileWorldCell compiler admitted CheckedEnvironment Set.empty))
                    :: IO (Either InputRejection ())
                  unless (either (\failure -> case failure of CheckedPurposeMismatch -> True; _ -> False)
                      (const False) replayCompile)
                    (fail "a completed World stage cursor compiled a replay")
                pure validation
            hPutStrLn stderr displacedLog
            unless (counterValues "world.cell.admission_parses" displacedLog == [1])
              (fail "interleaved plan issuance changed authenticated receipt reparsing")
            case validated of
              Left refusal -> fail ("admitted real preparation refused its plan: " ++ show refusal)
              Right admitted
                | worldCellPreparePlan (heldWorldCellQuestion admitted) /= planBytes ->
                    fail "admission changed the prepared plan bytes"
                | length (cellPlanItems (heldWorldCellPlan admitted)) /= 1 ->
                    fail "admission lost its actual parsed execution item"
                | heldWorldCellSlots admitted /= slots ->
                    fail "admitted preparation lost its matched slot collection"
                | otherwise -> do
                    checkOfferedWorldItem compiler prepareRequest
                    -- These small native controls exercise the same admitted
                    -- producer and its global stage ordinals. The shipped
                    -- runtime-template tests remain the end-to-end oracle.
                    forM_
                      [("imports","import Data.Maybe (Maybe(..))",[(0,PlannedPrologue 11)],["prologue"])
                      ,("type-only","type OwnedAlias = Int",[(0,PlannedDeclaration 12)],["declaration"])
                      ,("declaration",unlines ["data OwnedStage = OwnedStage Int"
                          ,"class OwnedStageClass value where ownedStageMethod :: value -> Int"
                          ,"instance OwnedStageClass OwnedStage where ownedStageMethod (OwnedStage value) = value"
                          ,"unreachedOwnedRequest :: Eff '[Replies] (RequestScope Int Int)"
                          ,"unreachedOwnedRequest = currentRequest @Int @Int"]
                        ,[(0,PlannedDeclaration 21)],["declaration"])
                      ,("mixed",unlines ["let baseStage = (7 :: Int)"
                          ,"data MixedStage = MixedStage Int"
                          ,"readMixedStage :: MixedStage -> Int"
                          ,"readMixedStage (MixedStage value) = value + baseStage"
                          ,"unreachedMixedRequest :: Eff '[Replies] (RequestScope Int Int)"
                          ,"unreachedMixedRequest = currentRequest @Int @Int"
                          ,"let answerStage = MixedStage baseStage"
                          ,"let resultStage = readMixedStage answerStage"]
                        ,[(0,PlannedBind 31),(1,PlannedDeclaration 32),(2,PlannedBind 33)
                          ,(3,PlannedBind 34)]
                        ,["exec","declaration","exec"])
                      ,("publication",unlines ["let publishedBaseStage = (7 :: Int)"
                          ,"readPublishedStage :: Int -> Int"
                          ,"readPublishedStage value = value + publishedBaseStage"]
                        ,[(0,PlannedBind 41),(1,PlannedDeclaration 42)]
                        ,["exec","declaration"])
                      ,("default-publication",unlines ["let defaultBaseStage = (7 :: Int)"
                          ,"class PublishedDefault value where"
                          ,"  readPublishedDefault :: value -> Int"
                          ,"  readPublishedDefault _ = defaultBaseStage"]
                        ,[(0,PlannedBind 51),(1,PlannedDeclaration 52)]
                        ,["exec","declaration"])
                      ,("transitive-publication",unlines ["let transitiveBaseStage = (7 :: Int)"
                          ,"readFirstStage :: Int -> Int"
                          ,"readFirstStage value = value + transitiveBaseStage"
                          ,"let unrelatedStage = ()"
                          ,"readLaterStage :: Int -> Int"
                          ,"readLaterStage value = readFirstStage value"]
                        ,[(0,PlannedBind 61),(1,PlannedDeclaration 62)
                          ,(2,PlannedBind 63),(3,PlannedDeclaration 64)]
                        ,["exec","declaration","exec","declaration"])
                      ,("source-family",unlines ["import qualified CacheEntry"
                          ,"import qualified CacheEven"
                          ,"readBootStage :: CacheEven.Payload Bool -> Bool"
                          ,"readBootStage value = value && CacheEntry.result"
                          ,"let bootAnswerStage = readBootStage True"]
                        ,[(0,PlannedPrologue 71),(1,PlannedDeclaration 72),(2,PlannedBind 73)]
                        ,["prologue","declaration","exec"])
                      ,("discard-input",unlines ["let discardedBaseStage = (7 :: Int)"
                          ,"discardedIdentityStage :: Int -> Int"
                          ,"discardedIdentityStage value = value"
                          ,"(discardedBaseStage :: Int)"]
                        ,[(0,PlannedBind 91),(1,PlannedDeclaration 92),(2,PlannedExpression)]
                        ,["exec","declaration","exec"])
                      ,("prior-package",unlines ["readPackageStage :: Int -> String"
                          ,"readPackageStage value = show value"
                          ,"let packageAnswerStage = readPackageStage 7"]
                        ,[(0,PlannedDeclaration 81),(1,PlannedBind 82)]
                        ,["declaration","exec"])] $ \(label,source,caseSlots,kinds) -> do
                      let metadataImports = "import Tidepool.Agent.Reply.Internal (Replies, RequestScope, currentRequest)\n"
                          ownTemplate = T.unpack (T.replace "{{CELL_IMPORTS}}"
                            ((if label == "mixed" then "import qualified Tidepool.Inspection.Display\n" else "")
                              <> (if label `elem` ["mixed","declaration"] then metadataImports else "")
                              <> "{{CELL_IMPORTS}}")
                            (if label == "discard-input" then renderedTemplate else T.pack template))
                          ownRecipe = recipe {worldCellSource=source,worldCellTemplate=ownTemplate}
                          ownDirectory = work </> ("world-stages-" ++ label)
                          ownPlan = planRequest {worldCellPlanRecipe=ownRecipe
                            ,worldCellPlanOutput=ownDirectory </> "plan.cbor"}
                      createDirectoryIfMissing True ownDirectory
                      ownPlanArgs <- decodeWorldArgs [WorldCellPlan ownPlan]
                      ownPlanBytes <- (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest ownPlanArgs) >=> finishCompletion)
                        runBoundWorldCellPlan
                      let ownPrepare = WorldCellPrepareRequest identity reference ownRecipe Nothing ownPlanBytes
                            (BS.replicate 32 9) 17 caseSlots ownDirectory (ownDirectory </> "prepared.cbor") [] []
                      ownArgs <- decodeWorldArgs [WorldCellPrepare ownPrepare]
                      (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest ownArgs) >=> finishCompletion) $ \request -> do
                        completions <- prepareWorldCell request >>= either
                          (fail . (("ordered World " ++ label ++ " refused: ") ++) . show) pure
                        unless (length completions == length kinds)
                          (fail "ordered World lost an actual stage completion")
                        when (label == "mixed") $ do
                          inputs <- maybe (fail "mixed World completion lost its issued inputs") pure
                            (preparedCompilationWorldInputs (last completions))
                          let imports = concatMap snd (worldCellExactImports inputs)
                              owners = Set.fromList [(unit,name,boot) | (_,name,boot,unit) <- imports]
                          unless (Set.fromList [("main","Tidepool.Inspection.Display",False)
                              ,("main","Tidepool.Session.Lib.G32",False)] `Set.isSubsetOf` owners)
                            (fail "virtualized declaration prefix lost its actual lexical import evidence")
                        when (label == "mixed") $ do
                          -- The declaration owns an effect site, but this final
                          -- target reaches only readMixedStage and its value.
                          turn <- BS.readFile (ownDirectory </> "item-3" </> "turn.cbor")
                          case deserialiseFromBytes decodeTerm (BL.fromStrict turn) of
                            Right (remaining,TList [TString "Bind",TList [_,_,_,TList sites,_]])
                              | BL.null remaining, null sites -> pure ()
                            _ -> fail "unreached predecessor effect metadata leaked into the final target"
                        bytes <- BS.readFile (worldCellPrepareOutput ownPrepare)
                        case deserialiseFromBytes decodeTerm (BL.fromStrict bytes) of
                          Right (remaining,TList [TString "TPCWPREP12",_,_,_
                            ,TList [TString "prepared",TList completed],_,_,TList typed,TList stages])
                              | BL.null remaining -> do
                                let stageKind entry = case entry of
                                      TList [TList (TString kind:_),TList _,TList _,TList _,TList _,TList _] -> kind
                                      _ -> "invalid"
                                    stageOrdinals entry = case entry of
                                      TList [_,TList ordinals,_,TList _,TList _,TList _] -> ordinals
                                      _ -> []
                                    stageReferences entry = case entry of
                                      TList [_,_,_,TList _,TList references,TList _] -> references
                                      _ -> []
                                    compilerReferences entry = case entry of
                                      TList [_,_,_,TList references,TList _,TList _] -> references
                                      _ -> []
                                    compilerReferencesAt ordinal = case drop ordinal stages of
                                      entry:_ -> compilerReferences entry
                                      _ -> []
                                    referencesAt ordinal = case drop ordinal stages of
                                      entry:_ -> stageReferences entry
                                      _ -> []
                                    inputRefs = concatMap stageReferences stages
                                    capturedByDeclaration entry = case entry of
                                      TList [TList [TInt 1,TInt 0,TInt 1],_,_,_,_,_,_] -> True
                                      _ -> False
                                unless (map stageKind stages == kinds
                                    && concatMap stageOrdinals stages == map (TInt . fromIntegral . fst) caseSlots
                                    && length completed == length caseSlots
                                    && length typed == length (filter (== "exec") kinds))
                                  (fail "ordered World changed stage kind, global ordinal, or executable-plan coverage")
                                unless (if label `elem` ["mixed","publication","default-publication","transitive-publication"]
                                    then any capturedByDeclaration (referencesAt 1)
                                    else null inputRefs)
                                  (fail "World execution inputs lost their actual native closure or original capture stage")
                                when (label == "discard-input") $ do
                                  assertPureDiscardReceipt (ownDirectory </> "item-2") 2
                                  let exactCheckedInput = case compilerReferencesAt 2 of
                                        [TList [TList [TInt 1,TInt 0,TInt 2],TString "discardedBaseStage"
                                          ,_,_,_,TInt 91,TBytes _]] -> True
                                        _ -> False
                                  unless (exactCheckedInput && null inputRefs)
                                    (fail "discarded expression lost its checked input or acquired runtime demand")
                                when (label == "mixed") $ do
                                  let direct entry = case entry of
                                        TList [TList [TInt 1,TInt 0,TInt 2],_,_,_,_,_,_] -> True
                                        _ -> False
                                  unless (any direct (referencesAt 2)
                                      && not (any capturedByDeclaration (referencesAt 2)))
                                    (fail "World stage failed to prefer its genuine current capture")
                                when (label == "transitive-publication") $
                                  unless (not (null (referencesAt 1))
                                      && referencesAt 3 == referencesAt 1
                                      && null (referencesAt 0) && null (referencesAt 2))
                                    (fail "later publication did not reuse the exact earlier selected capture")
                          _ -> fail "ordered World omitted its terminal stage table"
                        forM_ caseSlots $ \(ordinal,slot) -> case slot of
                          PlannedBind _ -> pure ()
                          PlannedExpression -> pure ()
                          _ -> do
                            -- Publishing an interface can need native bodies later. It has no
                            -- executable package target, including for the private checking root.
                            receipt <- BS.readFile (ownDirectory </> ("stage-" ++ show ordinal) </> "certified-products.cbor")
                            case deserialiseFromBytes decodeTerm (BL.fromStrict receipt) of
                              Right (remaining,TList [TString "TPCERT",TInt version,TList
                                  (TString "segment-originals-manifest":fields)])
                                | BL.null remaining
                                , let links = case (version,drop 7 fields) of
                                        (14,[TList [],table]) -> Just table
                                        (16,[table,TList [TBytes _,TInt _]]) -> Just table
                                        _ -> Nothing
                                , Just (TList [TInt 5,TBytes _,TList [],TList [],TList [],TList [],TList []]) <- links -> pure ()
                              _ -> fail ("declaration acquired an executable package target: " ++ label)
                            bytes <- BS.readFile (ownDirectory </> ("item-" ++ show ordinal) </> "world-item.cbor")
                            case deserialiseFromBytes decodeTerm (BL.fromStrict bytes) of
                              Right (remaining,TList (TString "TPCWORIGINAL1":fields))
                                | BL.null remaining,length fields == 7 -> pure ()
                              _ -> fail "original stage emitted an executable item surrogate"
                        when (label == "declaration") $ do
                          grant <- either fail pure (compilerExecutionGrant 2)
                          (withCompilerExecutor (const (pure ())) grant >=> finishCompletion) $ \executor -> do
                            let metadataDirectory = ownDirectory </> "metadata-history-control"
                                metadataRecipe = ownRecipe {worldCellSource=source ++ "\nlet metadataSuccessor = (7 :: Int)\n"}
                                metadataPlan = ownPlan {worldCellPlanRecipe=metadataRecipe
                                  ,worldCellPlanOutput=metadataDirectory </> "plan.cbor"}
                            createDirectory metadataDirectory
                            metadataPlanArgs <- decodeWorldArgs [WorldCellPlan metadataPlan]
                            metadataPlanBytes <- (withBoundCompilerRequest (const (pure ())) compiler
                              (admitFixtureRequest metadataPlanArgs) >=> finishCompletion) runBoundWorldCellPlan
                            let metadataPrepare = ownPrepare {worldCellPrepareRecipe=metadataRecipe
                                  ,worldCellPreparePlan=metadataPlanBytes
                                  ,worldCellPrepareSlots=caseSlots ++ [(1,PlannedBind 22)]
                                  ,worldCellPrepareDirectory=metadataDirectory
                                  ,worldCellPrepareOutput=metadataDirectory </> "prepared.cbor"}
                            firstAdmission <- scopedValidateWorldCell compiler grant executor metadataPrepare >>= either (fail . show) pure
                            issued <- scopedPrepareWorldCellStage compiler firstAdmission >>= maybe
                              (fail "Name control lost its real declaration stage") pure
                            declaration <- maybe (fail "metadata control lost its planned declaration owner") pure
                              (heldWorldCellStageOriginal issued)
                            compiled <- scopedCompileWorldCell compiler firstAdmission (PreparedProducts Nothing) Set.empty
                            stage <- maybe (fail "Name control lost its paired compiler stage") pure
                              (completedCompilerWorldStage compiled)
                            inputs <- bindWorldStageInputs stage Nothing
                            withWorldStageCompilation inputs $ \prepared recovery actualExecutor -> do
                              let environment = prHscEnv (pprPipelineResult prepared)
                                  owner = tcg_mod (prTargetTcGblEnv (pprPipelineResult prepared))
                                  captureDirectory = metadataDirectory </> "name-projection-control"
                              createDirectory captureDirectory
                              projection <- prepareCompilerProjectionContext prepared Map.empty owner scaffoldTargetName [] Nothing
                              rawProducts <- prepareOriginalProductsForRoots Nothing (pprNativeInputBasis prepared) (Just (pprReuseContext prepared))
                                (compilerPreparedBodies recovery) (Just (compilerOriginalProjections recovery)) actualExecutor
                                (Just inputs) environment (compilationScope <$> preparedExactCompilation prepared)
                                (pprProductInterfaces prepared) projection Set.empty (pprModules prepared)
                              originals <- newPreparedWorldInterfaceArtifacts inputs captureDirectory
                              admittedProducts <- admitCurrentOriginalProducts originals captureDirectory prepared
                                (withWorldStageInputs (Just inputs) rawProducts)
                              currentInventory <- maybe (fail "metadata control lost its admitted inventory") pure
                                (preparedCurrentOriginalInventory admittedProducts)
                              let deliveries = NativeInventory.inventoryEmittedModules (currentNativeInventory currentInventory)
                                  hasSeals value =
                                    let body = NativeInventory.emittedModuleEncoding value
                                        (_,_,iface,_) = moduleProductInput body
                                        seals = NativeInventory.emittedModuleSeals value
                                        matches seal bytes = sha256HexText seal == T.pack (artifactSha256 (captureArtifactBytes bytes))
                                    in matches (NativeInventory.emittedInterfaceSeal seals) iface
                                      && matches (NativeInventory.emittedNativeSeal seals) (moduleProductBytes body)
                              unless (not (null deliveries) && all hasSeals deliveries)
                                (fail "World products lost their physical interface or native seals")
                              let ownMetadata = currentOriginalGroupMetadata currentInventory
                                  metadataIdentity (constructors,sites) =
                                    (map issuedConstructorIdentity constructors,sites)
                              let declarationMetadata = Map.filterWithKey
                                    (\(_,name,_,_) _ -> name == T.pack (plannedModule declaration)) ownMetadata
                                  issuedSites = concatMap snd (Map.elems declarationMetadata)
                              unless (not (null issuedSites)
                                  && any (not . null . Effect.ysInputTypeWitnesses) issuedSites
                                  && all (all (maybe False (isJust . encodeCheckedTypeWitness))
                                    . Effect.ysInputTypeWitnesses) issuedSites)
                                (fail "admitted original metadata lost its effect sites or producer-sealed input witnesses")
                              (coordinate,selectedMetadata,otherMetadata) <- case
                                  [(key,value,other) | (key,value) <- Map.toAscList declarationMetadata
                                    , not (null (snd value))
                                    , other <- Map.elems ownMetadata
                                    , metadataIdentity value /= metadataIdentity other] of
                                triple:_ -> pure triple
                                [] -> fail "metadata version control lacks distinct actual compiled group metadata"
                              let (unit,name,_,ordinal) = coordinate
                                  versionA = (unit,name,Just "metadata-version-a",ordinal)
                                  versionB = (unit,name,Just "metadata-version-b",ordinal)
                                  exact = Map.singleton versionA selectedMetadata
                                  alternative = Map.singleton versionB otherMetadata
                              -- These are pure selector controls with genuine compiled
                              -- values; they do not manufacture a compiler-stage owner.
                              forM_ [[alternative,exact],[exact,alternative]] $ \history -> do
                                wanted <- either fail pure (selectStageGroupMetadata history versionA)
                                unrelated <- either fail pure (selectStageGroupMetadata history versionB)
                                unless (metadataIdentity wanted == metadataIdentity selectedMetadata
                                    && metadataIdentity unrelated == metadataIdentity otherMetadata)
                                  (fail "metadata selection ignored an exact version or rejected an unused alternative")
                              forM_ [versionA,coordinate] $ \missing -> unless
                                  (either (const True) (const False) (selectStageGroupMetadata [alternative] missing))
                                (fail "metadata selection accepted only a wrong-version predecessor")
                              unless (either (const True) (const False) (lookupStageGroupMetadata inputs coordinate))
                                (fail "current-stage metadata was accepted as predecessor metadata")
                              (pendingProducts,_,stageLog) <- captureDiagnosticsWithCounters
                                [("exact_scope.certificate_decodes",0)] $
                                  stageWorldProducts [] mempty originals captureDirectory inputs admittedProducts
                              hPutStrLn stderr stageLog
                              let staged = pendingWorldNative pendingProducts
                                  certificates = [path | (path,_) <- stagedOriginalOutputFiles staged
                                    , ".finalized.certificate.cbor" `isSuffixOf` path]
                                  receiptDirectory = work </> ".exact-compilations"
                                  receiptSnapshot = do
                                    entries <- listDirectory work
                                    if ".exact-compilations" `elem` entries
                                      then do
                                        names <- sort <$> listDirectory receiptDirectory
                                        forM names $ \entry -> do
                                          bytes <- BS.readFile (receiptDirectory </> entry </> "receipt.cbor")
                                          pure (entry,bytes)
                                      else pure []
                              when (null certificates)
                                (fail "World stage lacks a genuine canonical certificate corruption control")
                              beforeCertificates <- listDirectory captureDirectory
                              when ("certified-products.cbor" `elem` beforeCertificates)
                                (fail "World stage published its certificate before completion")
                              forM_ certificates $ \path ->
                                bracket (BS.readFile path) (BS.writeFile path) $ \owned ->
                                  forM_ [Nothing,Just (BS.singleton 0)] $ \replacement -> do
                                    before <- receiptSnapshot
                                    case replacement of
                                      Nothing -> removeFile path
                                      Just bytes -> BS.writeFile path bytes
                                    (refused,diagnostics) <- captureDiagnostics
                                      (try (publishStagedOriginalProducts prepared staged)
                                        :: IO (Either IOException CertifiedOriginalProducts))
                                    after <- receiptSnapshot
                                    files <- listDirectory captureDirectory
                                    unless (case refused of
                                        Left failure -> before == after
                                          && "certified-products.cbor" `notElem` files
                                          && case replacement of
                                            Nothing -> path `isInfixOf` show failure
                                            Just bytes -> "fresh exact output changed before publication" `isInfixOf` show failure
                                              && length (counterValues ("hash_bytes.observed_file." ++ digest bytes) diagnostics) == 1
                                        Right _ -> False)
                                      (fail "corrupt World canonical output published authority or missed its actual observation")
                                    BS.writeFile path owned
                              selected <- withStagedOriginalBindings prepared (Just staged) projection
                              repeated <- withStagedOriginalBindings prepared (Just staged) selected
                              unless (projectionCurrentOriginals selected == projectionCurrentOriginals repeated)
                                (fail "repeated certified Name association changed native availability")
                              case Map.toAscList (projectionCurrentOriginals selected) of
                                (name,identity):(_,other):_ | identity /= other -> do
                                  refused <- try (withStagedOriginalBindings prepared (Just staged)
                                    projection {projectionCurrentOriginals=Map.singleton name other})
                                    :: IO (Either StagedProductFailure ProjectionContext)
                                  unless (case refused of
                                      Left (CertifiedNameConflict before after) -> before == other && after == identity
                                      _ -> False)
                                    (fail "certified Name accepted another actual binder identity")
                                  -- Vary only the projection input. The certification is
                                  -- unchanged; an actual erased wrapper Name is not a
                                  -- second native group or another issued authority.
                                  home <- maybe (fail "Name control lost its completed home") pure
                                    (lookupHpt (hsc_HPT environment) (moduleName owner))
                                  alias <- case [varName identifier | identifier <- typeEnvIds (md_types (hm_details home))
                                      , Map.notMember (varName identifier) (projectionCurrentOriginals selected)] of
                                    value:_ -> pure value
                                    _ -> fail "Name alias control has no actual unselected compiler binder"
                                  aliases <- withStagedOriginalBindings prepared (Just staged)
                                    projection {projectionCurrentOriginals=Map.singleton alias identity}
                                  unless (Map.lookup alias (projectionCurrentOriginals aliases) == Just identity
                                      && Map.lookup name (projectionCurrentOriginals aliases) == Just identity)
                                    (fail "two actual Names could not retain one certified identity")
                                _ -> fail "Name refusal control needs two distinct certified binders"
                              -- Product bytes alone do not advance the compiler cursor.
                              withCompiledWorldStage stage (\_ _ -> pure ())
                              completedProducts <- completeWorldProducts pendingProducts Set.empty [] []
                              successorIssued <- scopedPrepareWorldCellStage compiler firstAdmission >>= maybe
                                (fail "metadata control lost its actual successor stage") pure
                              successorSource <- maybe (fail "metadata control lost its typed successor plan") pure
                                (heldWorldCellStageTypedSource successorIssued)
                              let prepareSuccessor packageSource sources environment admissions segment = do
                                    batch <- prepareTypedSegmentSessionBindings packageSource sources environment admissions segment
                                      (metadataDirectory </> "successor-typed-session")
                                    pure (typedSegmentSessionEnvironment batch, typedSegmentSessionGlobals batch,
                                      typedSegmentSessionInterfaces batch)
                              successor <- scopedCompileWorldCell compiler firstAdmission
                                (WithTypedSegmentPreparation prepareSuccessor
                                  (PreparedSegmentProducts (preparedTypedSegmentPlan successorSource) Nothing)) Set.empty
                              successorStage <- maybe (fail "metadata control lost its compiled successor") pure
                                (completedCompilerWorldStage successor)
                              successorInputs <- bindWorldStageInputs successorStage (Just completedProducts)
                              -- Revisit genuine predecessor bodies through the successor's
                              -- production worklist. Their completed native authority must
                              -- survive normalization even without ambient prior Name maps.
                              -- Keep their genuine canonical interfaces with the replayed
                              -- bodies, as ordinary canonical recovery does before lowering.
                              withWorldStageCompilation successorInputs $ \later laterRecovery laterExecutor -> do
                                let laterEnv = prHscEnv (pprPipelineResult later)
                                    priorBinders = stagedOriginalBinders staged
                                    replayInterfaces = Map.union (pprProductInterfaces later) (pprProductInterfaces prepared)
                                    priorOwners = Set.fromList
                                      [module_ | (module_,Right groups) <- preparedModuleProductOutcomes (preparedProductInventory rawProducts)
                                        , any (any (`Set.member` priorBinders) . projectedBinders) groups]
                                    -- Only the compiler's source inputs can be replayed as
                                    -- whole modules. The index also includes support
                                    -- components selected while resolving those inputs.
                                    isPrior = (`Set.member` priorOwners) . pmModule
                                    priorModules = filter isPrior (pprModules prepared)
                                    components = filter (\body -> isPrior body && isJust (pmHomeUnit body))
                                      (indexedHomeModules (preparedProductIndex rawProducts))
                                    emitted context = Set.fromList
                                      [binder | (_,Right groups) <- preparedModuleProductOutcomes (preparedProductInventory context)
                                        , group <- groups, binder <- projectedBinders group]
                                laterProjection <- prepareCompilerProjectionContext later Map.empty
                                  (tcg_mod (prTargetTcGblEnv (pprPipelineResult later))) scaffoldTargetName [] Nothing
                                let replay priorInputs modules = prepareOriginalProductsForRoots Nothing (pprNativeInputBasis later)
                                      (Just (pprReuseContext later)) (compilerPreparedBodies laterRecovery)
                                      (Just (compilerOriginalProjections laterRecovery)) laterExecutor
                                      priorInputs laterEnv (compilationScope <$> preparedExactCompilation later)
                                      replayInterfaces laterProjection priorBinders modules
                                successorRaw <- replay (Just successorInputs) (pprModules later)
                                let successorDirectory = metadataDirectory </> "successor-package-demand"
                                createDirectory successorDirectory
                                successorInterfaces <- newPreparedWorldInterfaceArtifacts successorInputs successorDirectory
                                successorProducts <- admitCurrentOriginalProducts successorInterfaces successorDirectory later
                                  (withWorldStageInputs (Just successorInputs) successorRaw)
                                successorInventory <- maybe (fail "successor lost its admitted package inventory") pure
                                  (preparedCurrentOriginalInventory successorProducts)
                                let demand = requiredAdmittedOriginalPackageDemand (currentNativeInventory successorInventory) Set.empty
                                predecessorBinder <- case [binder
                                    | (actualOwner,Right groups) <- preparedModuleProductOutcomes (preparedProductInventory rawProducts)
                                    , (T.pack (unitString (moduleUnit actualOwner)),T.pack (moduleNameString (moduleName actualOwner))) == (unit,name)
                                    , group <- groups, fromIntegral (projectedOriginalOrdinal group) == ordinal
                                    , binder <- projectedBinders group] of
                                  binder:_ -> pure binder
                                  [] -> fail "prior package control lost its recorded producer group"
                                reachedPrior <- either (fail . show) pure (demand [ExternalOriginalReference predecessorBinder])
                                let groups = originalExternalPriorHomeGroups reachedPrior
                                unless (Map.member coordinate groups && demand [] == Right emptyOriginalExternalDemand) $
                                  fail "successor package demand lost its exact predecessor coordinate or selected an unused group"
                                either fail pure (validateStagedPriorHomeGroups (Just staged) groups)
                                unless (not (null priorModules) && not (Set.null (emitted rawProducts `Set.intersection` priorBinders)))
                                  (fail "prior projection control has no genuinely emitted certified binders")
                                when (null components) (fail "prior projection control lacks a selected support component")
                                forM_ components $ \body -> case preparedModuleProductOutcomes
                                    (projectOriginalHomeModuleProducts (pprNativeInputBasis prepared) environment
                                      (pprProductInterfaces prepared) projection Set.empty [body]) of
                                  [(actual, Left (InvalidPreparedRepresentation _))] | actual == pmModule body -> pure ()
                                  _ -> fail "a selected support component was accepted as a whole source module"
                                withoutPrior <- replay Nothing priorModules
                                unless (not (Set.null (emitted withoutPrior `Set.intersection` priorBinders)))
                                  (fail "same-input HOME control did not emit without certified prior standing")
                                forM_ [priorModules,map (filterPreparedBindings (const False)) priorModules] $ \modules ->
                                  forM_ [1 :: Int,2] $ \attempt -> do
                                    (replayed,replayDiagnostics) <- captureDiagnostics (replay (Just successorInputs) modules)
                                    when (attempt == 2) $ unless
                                      (any (> 0) (counterValues "original_raw_cache_hits" replayDiagnostics))
                                      (fail "prior native replay did not exercise the real worklist cache")
                                    let outcomes = preparedModuleProductOutcomes (preparedProductInventory replayed)
                                        refused (module_,Left (NativeInventoryProjectionError (ImportedModuleCannotEmitHome actual))) =
                                          module_ == actual && module_ `Set.member` priorOwners
                                        refused _ = False
                                    unless (length outcomes == length modules && all refused outcomes)
                                      (fail ("successor HOME projection accepted a prior native module: "
                                        ++ show [(moduleNameString (moduleName module_),either (Left . show) (Right . length) outcome)
                                          | (module_,outcome) <- outcomes]))
                              forM_ (Map.toAscList ownMetadata) $ \(key,expected) -> do
                                retained <- either fail pure (lookupStageGroupMetadata successorInputs key)
                                unless (metadataIdentity retained == metadataIdentity expected)
                                  (fail "stage completion dropped metadata outside the declaration checking root")
                              unless (either (const True) (const False) (lookupStageGroupMetadata successorInputs versionA))
                                (fail "real stage lookup dropped the requested version")
                              published <- publishStagedOriginalProducts prepared staged
                              publishedBytes <- BS.readFile (captureDirectory </> "certified-products.cbor")
                              unless (not (null (certifiedOriginalProducts published))
                                  && lookup (captureDirectory </> "certified-products.cbor")
                                    (stagedOriginalOutputFiles staged) == Just (SHA.hash publishedBytes,Nothing))
                                (fail "restored World stage did not publish its genuine original certificate")
                              stale <- try (withCompiledWorldStage stage (\_ _ -> pure ()))
                                :: IO (Either InputRejection ())
                              repeatedFinish <- try (void (completeWorldProducts pendingProducts Set.empty [] [])) :: IO (Either InputRejection ())
                              forM_ [stale,repeatedFinish] $ \refused -> unless
                                (case refused of Left CheckedPurposeMismatch -> True; _ -> False)
                                (fail "sealed stage allowed another borrow or completion")
                              siblingAdmission <- scopedValidateWorldCell compiler grant executor ownPrepare >>= either (fail . show) pure
                              _ <- scopedPrepareWorldCellStage compiler siblingAdmission >>= maybe
                                (fail "sibling control lost its declaration stage") pure
                              sibling <- scopedCompileWorldCell compiler siblingAdmission (PreparedProducts Nothing) Set.empty
                              siblingStage <- maybe (fail "sibling control lost its paired compiler stage") pure
                                (completedCompilerWorldStage sibling)
                              crossed <- try (void (bindWorldStageInputs siblingStage (Just completedProducts)))
                                :: IO (Either WorldCellRefusal ())
                              unless (case crossed of Left WorldCellCorrupt -> True; _ -> False)
                                (fail "same-World sibling accepted an unrelated completed predecessor")
                        mapM_ (commitPreparedWorldDependencies request) completions
                        when (label == "source-family") $ do
                          grant <- either fail pure (compilerExecutionGrant 2)
                          (withCompilerExecutor (const (pure ())) grant >=> finishCompletion) $ \executor -> do
                            firstAdmission <- scopedValidateWorldCell compiler grant executor ownPrepare >>= either (fail . show) pure
                            _ <- scopedPrepareWorldCellStage compiler firstAdmission >>= maybe
                              (fail "unsealed control lost its actual Original stage") pure
                            compiled <- scopedCompileWorldCell compiler firstAdmission (PreparedProducts Nothing) Set.empty
                            -- A real compiler completion is still not a certified
                            -- stage. Neither rendering nor another frontend pass
                            -- may consume its successor before product sealing.
                            unsealed <- try (void (scopedPrepareWorldCellStage compiler firstAdmission))
                              :: IO (Either InputRejection ())
                            replayed <- try (void (scopedCompileWorldCell compiler firstAdmission (PreparedProducts Nothing) Set.empty))
                              :: IO (Either InputRejection ())
                            forM_ [unsealed,replayed] $ \refused ->
                              unless (either (\failure -> case failure of CheckedPurposeMismatch -> True; _ -> False)
                                  (const False) refused)
                                (fail "uncertified World completion advanced or replayed its stage")
                            stage <- maybe (fail "source-only control lost its compiled prologue") pure
                              (completedCompilerWorldStage compiled)
                            inputs <- bindWorldStageInputs stage Nothing
                            withWorldStageCompilation inputs $ \prepared recovery actualExecutor -> do
                              let environment = prHscEnv (pprPipelineResult prepared)
                                  owner = tcg_mod (prTargetTcGblEnv (pprPipelineResult prepared))
                                  directory = ownDirectory </> "source-only-control"
                              createDirectory directory
                              projection <- prepareCompilerProjectionContext prepared Map.empty owner scaffoldTargetName [] Nothing
                              raw <- prepareOriginalProductsForRoots Nothing (pprNativeInputBasis prepared)
                                (Just (pprReuseContext prepared)) (compilerPreparedBodies recovery)
                                (Just (compilerOriginalProjections recovery)) actualExecutor (Just inputs) environment
                                (compilationScope <$> preparedExactCompilation prepared)
                                (pprProductInterfaces prepared) projection Set.empty (pprModules prepared)
                              interfaces <- newPreparedWorldInterfaceArtifacts inputs directory
                              admitted <- admitCurrentOriginalProducts interfaces directory prepared
                                (withWorldStageInputs (Just inputs) raw)
                              pending <- stageWorldProducts [] mempty interfaces directory inputs admitted
                              let staged = pendingWorldNative pending
                              published <- publishStagedOriginalProducts prepared staged
                              unless (Map.member ("main","CacheEntry") (certifiedSourceOriginals published)
                                  && all (\product -> let (unit,name,_,_) = moduleProductInput product
                                        in (unit,name) /= ("main","CacheEntry")) (certifiedOriginalProducts published)
                                  && null (pprAcceptedCandidates prepared)
                                  && Set.null (Set.filter (\identity -> symbolUnit identity == "main"
                                        && symbolModule identity == "CacheEntry") (stagedOriginalBinders staged)))
                                (fail "source-only control lacks an actual capture without prior native ownership")
                              completed <- completeWorldProducts pending Set.empty [] []
                              (_,recoveryDiagnostics) <- captureDiagnostics $ do
                                _ <- scopedPrepareWorldCellStage compiler firstAdmission >>= maybe
                                  (fail "source-only control lost its declaration successor") pure
                                successor <- scopedCompileWorldCell compiler firstAdmission (PreparedProducts Nothing) Set.empty
                                successorStage <- maybe (fail "source-only control lost its compiled successor") pure
                                  (completedCompilerWorldStage successor)
                                successorInputs <- bindWorldStageInputs successorStage (Just completed)
                                withWorldStageCompilation successorInputs $ \later laterRecovery laterExecutor -> do
                                  let laterEnv = prHscEnv (pprPipelineResult later)
                                      laterOwner = tcg_mod (prTargetTcGblEnv (pprPipelineResult later))
                                  laterProjection <- prepareCompilerProjectionContext later Map.empty laterOwner scaffoldTargetName [] Nothing
                                  recovered <- prepareOriginalProductsForRoots Nothing (pprNativeInputBasis later)
                                    (Just (pprReuseContext later)) (compilerPreparedBodies laterRecovery)
                                    (Just (compilerOriginalProjections laterRecovery)) laterExecutor (Just successorInputs) laterEnv
                                    (compilationScope <$> preparedExactCompilation later)
                                    (pprProductInterfaces later) laterProjection (stagedOriginalBinders staged) (pprModules later)
                                  unless (any (\(module_,outcome) -> moduleNameString (moduleName module_) == "CacheEntry"
                                      && either (const False) (not . null) outcome)
                                      (preparedModuleProductOutcomes (preparedProductInventory recovered)))
                                    (fail "source-only canonical capture did not produce its demanded native groups")
                              unless (any (> 0) (counterValues "world.cell.prior_source_preparations" recoveryDiagnostics))
                                (fail "source-only control did not exercise prior canonical recovery")
                    pure admitted
          runScope (pure ()) $ \compiler -> do
            let question = heldWorldCellQuestion admission
            ready <- scopedEnsureWorld compiler (ExactInputsRequest identity
              (ResidentExactInputs (worldCellPrepareRealization question)))
            case ready of
              ExactInputsReady _ _ _ -> pure ()
              other -> fail ("scope substitution control lost the actual retained world: " ++ show other)
            crossed <- try (void (scopedCompileWorldCell compiler admission CheckedEnvironment Set.empty))
              :: IO (Either InputRejection ())
            unless (either (\failure -> case failure of CheckedPurposeMismatch -> True; _ -> False)
                (const False) crossed)
              (fail "another compiler scope consumed the original scope's admission")
          let acrossQuestion = heldWorldCellQuestion admission
              acrossRecipe = (worldCellPrepareRecipe acrossQuestion)
                {worldCellSource="import WorldObservationNames\n(1 :: Int)"}
              acrossReference = worldCellPrepareRealization acrossQuestion
              acquireAcross compiler = do
                ready <- scopedEnsureWorld compiler (ExactInputsRequest identity (ResidentExactInputs acrossReference))
                case ready of
                  ExactInputsReady _ actual _ | actual == acrossReference -> pure ()
                  _ -> fail "cross-END plan lost its held World realization"
          acrossBytes <- runScope (pure ()) $ \compiler -> do
            args <- decodeWorldArgs [WorldCellPlan (fixtureWorldPlan facts
              acrossRecipe Nothing (work </> "across-end-plan.cbor"))]
            (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest args)
              >=> finishCompletion) runBoundWorldCellPlan
          assertLogicalWorldCellPlanReceipt acrossBytes
          (_,acrossLog) <- captureDiagnostics $ runScope (pure ()) $ \compiler -> do
            acquireAcross compiler
            args <- decodeWorldArgs [WorldCellPrepare (WorldCellPrepareRequest identity acrossReference
              acrossRecipe Nothing acrossBytes (BS.replicate 32 44) 17
              [(0,PlannedPrologue 143),(1,PlannedExpression)]
              (work </> "across-end") (work </> "across-end.cbor") [] [])]
            (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest args)
              >=> finishCompletion) $ \request ->
                boundWorldCellPreparation request >>= either (fail . show) (const (pure ()))
          hPutStrLn stderr acrossLog
          unless (counterValues "world.cell.admission_parses" acrossLog == [1])
            (fail "fresh request did not reparse the exact cross-END receipt")
          let original = heldWorldCellQuestion admission
              originalRecipe = worldCellPrepareRecipe original
              reference = worldCellPrepareRealization original
              cancellationRecipe = originalRecipe
                {worldCellTemplate=T.unpack (T.replace "{{CELL_IMPORTS}}"
                  "import WorldCancellationNames\n{{CELL_IMPORTS}}" (T.pack (worldCellTemplate originalRecipe)))
                ,worldCellSource="let cancellationResult = cancellationName"}
              cancellationQuestion = fixtureWorldPlan facts cancellationRecipe Nothing
                (work </> "cancellation-plan.cbor")
              acquire compiler = do
                ready <- scopedEnsureWorld compiler (ExactInputsRequest identity (ResidentExactInputs reference))
                case ready of
                  ExactInputsReady actual realization _ | actual == identity && realization == reference -> pure ()
                  _ -> fail "native cancellation control lost its exact held realization"
              issueCancellation compiler = do
                args <- decodeWorldArgs [WorldCellPlan cancellationQuestion]
                bytes <- (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest args)
                  >=> finishCompletion) runBoundWorldCellPlan
                prepareArgs <- decodeWorldArgs [WorldCellPrepare (WorldCellPrepareRequest identity reference
                  cancellationRecipe Nothing bytes (BS.replicate 32 45) 17 [(0,PlannedBind 145)]
                  (work </> "cancellation-native") (work </> "cancellation-native.cbor") [] [])]
                (withBoundCompilerRequest (const (pure ())) compiler (admitFixtureRequest prepareArgs)
                  >=> finishCompletion) $ \request -> do
                    completed <- prepareWorldCell request >>= either (fail . show) pure
                    mapM_ (commitPreparedWorldDependencies request) completed
          fired <- newIORef False
          requestOwner <- myThreadId
          let frontendMarker = "tidepool-canonical-frontend module=WorldCancellationNames"
              requireChildTimings completed log = do
                unless (not ("[compiler diagnostics truncated at 4 MiB]" `isInfixOf` log))
                  (fail "World child timing control has incomplete diagnostics")
                let phases = [("world_stage_setup","before_compile_cycle",True)]
                      ++ [("world_completion",phase,completed)
                        | phase <- ["dependency_staging","dependency_basis_freeze"]]
                forM_ phases $ \(parent,phase,finished) -> do
                  let marker = "tidepool-timing-detail parent=" ++ parent ++ " phase=" ++ phase ++ " "
                      rows = filter (marker `isPrefixOf`) (lines log)
                  unless (length rows == if finished then 1 else 0)
                    (fail ("World child timing completion differs for " ++ phase))
                  forM_ rows $ \row -> unless (all (`isInfixOf` row)
                      [" start_ns="," end_ns="," wall_ns="," cpu_ns="," rts_scope=process_delta"])
                    (fail "World child timing omitted its clock/counter scope")
          ((interrupted,poisoned),cancelledLog) <- captureDiagnostics $ runScope (pure ()) $ \compiler -> do
            acquire compiler
            interrupted <- try (withDiagnosticWriteFault frontendMarker fired
              (cancelCompilerRequestFromWorker requestOwner) (issueCancellation compiler)) :: IO (Either AsyncException ())
            poisoned <- try (scopedRunGhc compiler (pure ())) :: IO (Either CompilerTransactionFailure ())
            pure (interrupted,poisoned)
          hPutStrLn stderr cancelledLog
          requireChildTimings False cancelledLog
          reached <- readIORef fired
          unless (reached && case interrupted of Left ThreadKilled -> True; _ -> False)
            (fail "native preparation did not propagate cancellation before dependency commitment")
          unless (case poisoned of Left CompilerTransactionFailed -> True; _ -> False)
            (fail "cancelled native preparation allowed its failed compiler phase to resume")
          let marker = "tidepool-count name=world.cell.source_frontends.main:WorldCancellationNames"
              (beforeFault,fromFault) = T.breakOn marker (T.pack cancelledLog)
              beforeCounts = counterValues "worlds.completed_source_modules" (T.unpack beforeFault)
              afterCounts = counterValues "worlds.completed_source_modules" (T.unpack fromFault)
          unless (not ("[compiler diagnostics truncated at 4 MiB]" `isInfixOf` cancelledLog)
              && not (T.null fromFault) && not (null beforeCounts) && not (null afterCounts)
              && all (== last beforeCounts) afterCounts)
            (fail "cancelled native preparation lost its settlement observations or committed a source module")
          nativeFired <- newIORef False
          let nativeCause = "injected native load failure at WorldCancellationNames frontend"
          (nativeFailure,nativeLog) <- captureDiagnostics $ runScope (pure ()) $ \compiler -> do
            acquire compiler
            try (withDiagnosticWriteFault frontendMarker nativeFired
              (throwIO (NativeReplyCorrupt nativeCause)) (issueCancellation compiler))
              :: IO (Either SomeException ())
          hPutStrLn stderr nativeLog
          requireChildTimings False nativeLog
          nativeReached <- readIORef nativeFired
          unless nativeReached (fail "native load fault did not reach the fresh GHC frontend")
          case nativeFailure of
            Left failure -> do
              unless (case fromException failure of
                  Just (NativeReplyCorrupt actual) -> actual == nativeCause
                  _ -> False)
                (fail ("GHC load lost its exact native failure: " ++ show failure))
              unless (isNothing (sourceFailureDiagnostics failure))
                (fail "native load failure was classified as a source diagnostic")
            Right _ -> fail "native load fault completed successfully"
          -- Recovery opens a fresh phase; the poisoned phase is never retried.
          (_,retryLog) <- captureDiagnostics $
            runScope (pure ()) $ \compiler -> acquire compiler >> void (issueCancellation compiler)
          hPutStrLn stderr retryLog
          requireChildTimings True retryLog
          pure (counterValues "world.cell.source_frontends.main:WorldCancellationNames" cancelledLog,
            counterValues "world.cell.source_frontends.main:WorldCancellationNames" retryLog,
            beforeCounts,afterCounts)
      outcome `seq` pure ()
      let observed name = maybe (fail ("counter was not selected for complete capture: " ++ name)) pure
            (capturedDiagnosticCounterValues counterEvidence name)
      forM_ ["CacheEntry","CacheEven","CacheOdd"] $ \name -> do
        frontends <- observed ("world.cell.source_frontends.main:" ++ name)
        unless (frontends == [1])
          (fail "later native demand replayed an already finalized SOURCE owner")
      priorPreparations <- observed "world.cell.prior_source_preparations"
      unless (sum priorPreparations > 0)
        (fail "SOURCE history did not prepare its newly demanded prior source body")
      cancellationFrontends <- observed "world.cell.source_frontends.main:WorldCancellationNames"
      unless (cancellationFrontends == [1,1,1])
        (fail ("cancelled native preparation published its pending captured source preparation: frontends="
          ++ show cancellationFrontends ++ "; cancellation/retry/publication=" ++ show outcome
          ++ "; globalCaptureTruncated=" ++ show ("[compiler diagnostics truncated at 4 MiB]" `isInfixOf` diagnostics)))
      admissionParses <- observed "world.cell.admission_parses"
      hPutStrLn stderr ("world.cell.admission_parses count=" ++ show (sum admissionParses))
      unless (not (null admissionParses) && all (== 1) admissionParses)
        (fail ("preparation did not reparse each admitted receipt: " ++ show admissionParses))

worldResidencyBoundaries :: IO ()
worldResidencyBoundaries = withCapturedWorldContext $ \handles work producer profile contextParcel scopePath -> do
  ownedScope <- ownedFixtureScope handles scopePath
  (_,continued) <- readScopeCodecFixture ownedScope
  case scopeCodecAcquisition continued of
    Just (ContinueCodecOriginals _ (TList images)) | not (null images) -> pure ()
    _ -> fail "World/image interleave requires actual continued original images"
  directory <- canonicalizePath work
  withRootedCompilerEnvironment directory $
    withQuietStdout (worldResidencyHistories handles work producer profile contextParcel ownedScope)

-- Reuse the actual compiled Context and owned arenas from the preparation
-- fixture. Added captured files exercise storage scale without issuing native
-- authority or compiling another fixed program.
worldResidencyHistories :: IORef [Handle] -> FilePath -> BS.ByteString -> BS.ByteString
  -> BS.ByteString -> FilePath -> IO ()
worldResidencyHistories handles work producer profile parcel scopePath = do
  let largeFiles = [(BS8.pack ("residency/" ++ show index ++ ".txt"),BS.empty)
        | index <- [0..4096 :: Int]]
      create label files = do
        let directory = work </> label
        createDirectory directory
        (path,_) <- writeWorldCellAdmissionPacketWithSources handles directory producer profile parcel files
        facts <- newExactInputOwner >>= \owner -> readWorldInputsWithOwner owner path
        let captured = Map.unions (map worldSourceFiles (worldSourceRoots (worldInputsSources facts)))
        unless (all (\(name,bytes) -> Map.lookup (BS8.unpack name) captured == Just bytes) files)
          (fail "World source admission lost a captured residency file")
        pure (path,worldInputsIdentity facts,worldInputsRetainedCharge facts)
      directories = Set.fromList . filter ("world." `isPrefixOf`) <$> listDirectory work
      ready expectedRoot expectedResidency outcome = case outcome of
        ExactInputsReady root reference residency | root == expectedRoot && expectedResidency residency -> pure reference
        other -> fail ("World residency outcome differs: " ++ show other)
      retained WorldRetainedAtAdmission = True
      retained _ = False
      requireMiss root outcome = case outcome of
        ExactInputsNeedsAcquisition missing WorldNotResidentOnThisWorker | missing == root -> pure ()
        other -> fail ("nonresident World did not request acquisition: " ++ show other)
  (firstPath,firstRoot,(firstCharge,firstEntries)) <- create "residency-first" largeFiles
  (secondPath,secondRoot,(secondCharge,_)) <- create "residency-second" (largeFiles ++ [("residency/second.txt","different captured source")])
  unless (firstEntries > 4096 && firstRoot /= secondRoot)
    (fail "residency history lacks distinct genuine Worlds above the former mixed entry limit")
  -- Exercise the actual default, independent of the launcher's optional override.
  bracket (lookupEnv "TIDEPOOL_RETAINED_ORIGINAL_INPUT_BYTES")
    (maybe (unsetEnv "TIDEPOOL_RETAINED_ORIGINAL_INPUT_BYTES") (setEnv "TIDEPOOL_RETAINED_ORIGINAL_INPUT_BYTES")) $ \_ -> do
    unsetEnv "TIDEPOOL_RETAINED_ORIGINAL_INPUT_BYTES"
    owner <- newExactInputOwner
    unless (optionalInputByteLimit (exactInputRetentionLimits owner) == 128 * 1024 * 1024)
      (fail "residency control did not exercise the default shared storage allowance")
    withResidentCompilerScopes [] $ \runScope -> do
      before <- directories
      reference <- runScope (pure ()) $ \compiler ->
        scopedEnsureWorld compiler (ExactInputsRequest firstRoot (CompleteExactInputs firstPath))
          >>= ready firstRoot retained
      after <- directories
      backing <- case Set.toList (after Set.\\ before) of
        [directory] -> pure (work </> directory)
        _ -> fail "retained World did not own exactly one new scratch directory"
      children <- listDirectory backing
      products <- listDirectory (backing </> "products")
      unless (children == ["products"] && null products)
        (fail "resident World wrote captured sources into scratch")
      runScope (pure ()) $ \compiler -> do
        same <- scopedEnsureWorld compiler (ExactInputsRequest firstRoot (ResidentExactInputs reference))
          >>= ready firstRoot retained
        unless (same == reference) (fail "END replaced a retained World realization")
        -- The same universe also retains ordinary captured inputs. A large
        -- World must reserve bytes without exhausting original-image slots.
        (_,legacy) <- captureDiagnostics $ do
          _ <- scopedReadExactScope compiler scopePath >>= either fail pure
          scopedReadExactScope compiler scopePath >>= either fail pure
        let retainedImages = counterValues "original_inputs.retained_encoded_bytes" legacy
            reservedWorld = counterValues "original_inputs.world_reserved_bytes" legacy
            certificateHits = counterValues "original_inputs.certificate.hits" legacy
            sharedCharges = counterValues "original_inputs.shared_optional_charged_bytes" legacy
        unless (sum retainedImages > 0
            && sum reservedWorld > 0
            && sum certificateHits > 0
            && not (null sharedCharges) && all (<= 128 * 1024 * 1024) sharedCharges)
          (fail ("retained World consumed image slots or split the shared byte allowance: "
            ++ show (retainedImages,reservedWorld,certificateHits,sharedCharges)))
      unchanged <- directories
      unless (unchanged == after)
        (fail "resident reuse replaced the retained World scratch directory")
  -- A valid oversized World remains usable through the current attempt; END
  -- retires it. Its typed reason supplies the actual reservation for the FIFO
  -- boundary below, rather than a fixture-derived budget guess.
  (firstBytes,secondBytes) <- withFixtureEnvironment "TIDEPOOL_RETAINED_ORIGINAL_INPUT_BYTES" "0" $ do
    before <- directories
    let acquisitions = [(firstPath,firstRoot,firstCharge),(secondPath,secondRoot,secondCharge)]
    sizes <- withResidentCompilerScopes [] $ \runScope -> forM acquisitions $ \(path,root,charge) -> do
      (reference,required) <- runScope (pure ()) $ \compiler -> do
        result <- scopedEnsureWorld compiler (ExactInputsRequest root (CompleteExactInputs path))
        (reference,required) <- case result of
          ExactInputsReady actual reference (WorldActiveOnly (WorldStorageAllowanceExceeded required limit))
            | actual == root && required == charge && required > 0 && limit == 0 -> pure (reference,required)
          other -> fail ("zero optional allowance changed valid World acquisition: " ++ show other)
        held <- scopedEnsureWorld compiler (ExactInputsRequest root (ResidentExactInputs reference))
        _ <- ready root (== WorldActiveOnly (WorldStorageAllowanceExceeded required 0)) held
        pure (reference,required)
      runScope (pure ()) $ \compiler ->
        scopedEnsureWorld compiler (ExactInputsRequest root (ResidentExactInputs reference)) >>= requireMiss root
      pure required
    after <- directories
    unless (before == after) (fail "active-only END left an unindexed physical World backing")
    -- A lane holding only World inputs can reach END during an ordinary
    -- compile. Pause after ordinary version selection, let END retire its
    -- backing, then publish. The next lane must see only its own backing.
    withConcurrentCompilerScopes [] $ \runScope -> do
      acquired <- newEmptyMVar
      retire <- newEmptyMVar
      done <- newEmptyMVar
      let active = \case
            WorldActiveOnly{} -> True
            _ -> False
          holder = runScope (pure ()) $ \compiler -> do
            void (scopedEnsureWorld compiler (ExactInputsRequest firstRoot (CompleteExactInputs firstPath))
              >>= ready firstRoot active)
            putMVar acquired (Right ())
            takeMVar retire
          finished result = do
            void (tryPutMVar acquired (result :: Either SomeException ()))
            putMVar done result
          observe line = when ("tidepool-count name=original_inputs.context_variants_selected " `isPrefixOf` line) $ do
            putMVar retire ()
            readMVar done >>= either throwIO pure
          check = do
            readMVar acquired >>= either throwIO pure
            withCompilerDiagnostics observe $ runScope (pure ()) $ \compiler ->
              void (scopedCompile compiler CheckedEnvironment Set.empty GeneralCompile
                Nothing (work </> "CanonicalSource.hs") [work] Nothing)
            tryReadMVar done >>= \case
              Just (Right ()) -> pure ()
              _ -> fail "World END did not complete inside ordinary publication"
            (_,events) <- captureDiagnostics $ runScope (pure ()) $ \compiler ->
              void (scopedEnsureWorld compiler (ExactInputsRequest secondRoot (CompleteExactInputs secondPath))
                >>= ready secondRoot active)
            let actual = counterValues "worlds.live_backing_nodes" events
            unless (any (> 0) actual && last actual == 0)
              (fail ("ordinary publication resurrected World backing: " ++ show actual))
      bracket (forkFinally holder finished)
        (\tid -> killThread tid >> void (readMVar done)) $ \_ ->
          timeout 60000000 check >>= maybe (fail "ordinary publication blocked World END") pure
    case sizes of
      [first,second] -> pure (first,second)
      _ -> fail "residency history lost an actual acquisition"
  -- The source captures differ, as do the logical and physical Worlds.
  -- Their independently checked compiler rows select the same arena bodies.
  -- Measure the cold physical input once, then test the exact shared boundary.
  let capture root path runScope = captureDiagnostics $ runScope (pure ()) $ \compiler ->
        scopedEnsureWorld compiler (ExactInputsRequest root (CompleteExactInputs path)) >>= ready root retained
      misses = sum . counterValues "original_inputs.content_miss_bytes"
      hits = sum . counterValues "original_inputs.content_hit_bytes"
  sharedBytes <- withResidentCompilerScopes [] $ \runScope -> do
    (_,cold) <- capture firstRoot firstPath runScope
    (_,warm) <- capture secondRoot secondPath runScope
    unless (misses cold > 0 && misses warm == 0 && hits warm == hits cold + misses cold)
      (fail ("independent World capture lost sealed original sharing (cold/warm misses,hits): "
        ++ show [(misses rows,hits rows) | rows <- [cold,warm]]))
    pure (misses cold)
  -- World storage and the ordinary original-image store share a budget.
  -- Compare both orders with cold acquisition. The second request must
  -- observe exactly the intersection, including at the tight boundary.
  let interleave firstWorld = withResidentCompilerScopes [] $ \runScope -> do
        let world = snd <$> capture firstRoot firstPath runScope
            ordinary = snd <$> captureDiagnostics (runScope (pure ()) $ \compiler ->
              scopedReadExactScope compiler scopePath >>= either fail (const (pure ())))
        (w,o) <- if firstWorld then (,) <$> world <*> ordinary
          else flip (,) <$> ordinary <*> world
        repeated <- ordinary
        pure (misses w,misses o,misses repeated,repeated)
  (_,warmScope,_,_) <- interleave True
  (warmWorld,coldScope,_,_) <- interleave False
  let overlap = coldScope - warmScope
      combined = firstBytes + coldScope - overlap
  unless (overlap > 0 && sharedBytes - warmWorld == overlap)
    (fail ("World and ordinary original sharing depends on order (cold/warm): "
      ++ show (sharedBytes,warmWorld,coldScope,warmScope)))
  forM_ [True,False] $ \order ->
    withFixtureEnvironment "TIDEPOOL_RETAINED_ORIGINAL_INPUT_BYTES" (show combined) $ do
      (_,_,again,details) <- interleave order
      let charged = counterValues "original_inputs.shared_optional_charged_bytes" details
      unless (again == 0 && charged == [combined])
        (fail ("ordinary capture lost bytes or double charged World bodies: "
          ++ show (order,combined,again,charged)))
  let together = firstBytes + secondBytes - sharedBytes
  unless (together > max firstBytes secondBytes) (fail "residency fixture lacks independent source charges")
  forM_ [together,together - 1] $ \limit ->
    withFixtureEnvironment "TIDEPOOL_RETAINED_ORIGINAL_INPUT_BYTES" (show limit) $
      withResidentCompilerScopes [] $ \runScope -> do
        (first,_) <- capture firstRoot firstPath runScope
        (second,_) <- capture secondRoot secondPath runScope
        unless (first /= second) (fail "shared input bytes aliased independent World realizations")
        runScope (pure ()) $ \compiler -> do
          found <- scopedEnsureWorld compiler (ExactInputsRequest firstRoot (ResidentExactInputs first))
          if limit == together then void (ready firstRoot retained found) else requireMiss firstRoot found
        runScope (pure ()) $ \compiler ->
          void (scopedEnsureWorld compiler (ExactInputsRequest secondRoot (ResidentExactInputs second))
            >>= ready secondRoot retained)
        when (limit < together) $ do
          (_,remaining) <- capture firstRoot firstPath runScope
          unless (misses remaining == 0 && hits remaining >= sharedBytes)
            (fail "eviction of a sibling dropped a still-owned body")
  -- The empty binding root is still reserved for every realization's
  -- demand index. Count its encoded bytes independently of the cache.
  owner <- newExactInputOwner
  original <- readWorldInputsWithOwner owner firstPath
  independent <- readWorldInputsWithOwner owner firstPath
  TList [_,_,TBytes receipt,_,_,_,_,_,_,_,TList blocks] <- BS.readFile firstPath >>= decode
  TList [tag,version,_,domain,producerTerm,profileTerm,scope,association,TBytes bindings,lexical] <- decode receipt
  bindingBytes <- case [BS.length body | TList [TBytes cid,TBytes body] <- blocks,cid == bindings] of
    [bytes] | bytes > 0 && Map.null (worldInputsBindings original) -> pure (toInteger bytes)
    _ -> fail "residency control needs one encoded empty binding root"
  let exact = firstBytes + bindingBytes
      noInputs = TList [TString "continue-originals",TList [],TList []]
      successor label selected offered = do
        primary <- worldFixtureCID (BS8.pack label)
        let next = encode (TList [tag,version,TBytes primary,domain,producerTerm,profileTerm,scope,association,TBytes bindings,selected])
            path = work </> (label ++ ".cbor")
        BS.writeFile path (encode (TList [TString "TPCWSUCC6",TBytes next,TList offered,TList [],TList [],TList [],noInputs]))
        facts <- worldSuccessorFacts <$> readWorldSuccessorWithOwner owner original path
        pure (path,worldInputsIdentity facts,facts)
  (path,nextRoot,next) <- successor "passive-successor" lexical []
  (forkPath,forkRoot,_) <- successor "passive-fork" lexical []
  let imports = encode (TList [TString "TPCWLEX2",TList [TString "import qualified Data.List as L"],TNull,TNull])
  changedRoot <- worldFixtureCID imports
  (_,_,changed) <- successor "lexical-change" (TBytes changedRoot) [TList [TBytes changedRoot,TBytes imports]]
  priorObject <- evaluate (worldInputsPayload original) >>= makeStableName
  nextObject <- evaluate (worldInputsPayload next) >>= makeStableName
  unless (nextRoot /= firstRoot && worldInputsCompilerIdentity next == worldInputsCompilerIdentity original
      && priorObject == nextObject && worldInputsPayload next == worldInputsPayload original
      && worldInputsPayload independent /= worldInputsPayload original
      && worldInputsPayload changed /= worldInputsPayload original)
    (fail "World payload ownership must follow exact passive inheritance")
  forM_ [exact,exact-1] $ \limit ->
    withFixtureEnvironment "TIDEPOOL_RETAINED_ORIGINAL_INPUT_BYTES" (show limit) $
      withResidentCompilerScopes [] $ \runScope -> do
        first <- runScope (pure ()) $ \compiler ->
          scopedEnsureWorld compiler (ExactInputsRequest firstRoot (CompleteExactInputs firstPath)) >>= ready firstRoot retained
        before <- directories
        second <- runScope (pure ()) $ \compiler ->
          scopedEnsureWorld compiler (ExactInputsRequest nextRoot (SuccessorExactInputs firstRoot first path)) >>= ready nextRoot retained
        unless (first /= second) (fail "a passive successor reused its predecessor's realization")
        let check root reference present = runScope (pure ()) $ \compiler -> do
              prior <- scopedEnsureWorld compiler (ExactInputsRequest root (ResidentExactInputs reference))
              if present then do
                actual <- ready root retained prior
                unless (actual == reference) (fail "resident lookup replaced a World realization")
              else requireMiss root prior
        check firstRoot first (limit == exact)
        check nextRoot second True
        -- Fork from the original when both fit. Otherwise advance from its
        -- sole remaining child. Only the oldest realization can be evicted.
        let (parentRoot,parent) = if limit == exact then (firstRoot,first) else (nextRoot,second)
        third <- runScope (pure ()) $ \compiler ->
          scopedEnsureWorld compiler (ExactInputsRequest forkRoot (SuccessorExactInputs parentRoot parent forkPath)) >>= ready forkRoot retained
        check firstRoot first False
        check nextRoot second (limit == exact)
        check forkRoot third True
        shared <- directories
        unless (shared == before) (fail "passive fork lost its inherited scratch directory")
        -- A new complete acquisition with equal compiler inputs pays in
        -- full, forcing the last passive payload and directory to retire.
        replacement <- runScope (pure ()) $ \compiler ->
          scopedEnsureWorld compiler (ExactInputsRequest firstRoot (CompleteExactInputs firstPath)) >>= ready firstRoot retained
        check forkRoot third False
        check firstRoot replacement True
        after <- directories
        unless (Set.size (shared Set.\\ after) == 1 && Set.size (after Set.\\ shared) == 1)
          (fail "last passive owner did not release exactly one backing")
  let allowance = max firstBytes secondBytes
  unless (allowance < firstBytes + secondBytes)
    (fail "FIFO control does not require eviction")
  withFixtureEnvironment "TIDEPOOL_RETAINED_ORIGINAL_INPUT_BYTES" (show allowance) $
    withResidentCompilerScopes [] $ \runScope -> do
      first <- runScope (pure ()) $ \compiler ->
        scopedEnsureWorld compiler (ExactInputsRequest firstRoot (CompleteExactInputs firstPath)) >>= ready firstRoot retained
      before <- directories
      second <- runScope (pure ()) $ \compiler ->
        scopedEnsureWorld compiler (ExactInputsRequest secondRoot (CompleteExactInputs secondPath)) >>= ready secondRoot retained
      after <- directories
      unless (Set.size (before Set.\\ after) == 1 && Set.size (after Set.\\ before) == 1)
        (fail "FIFO eviction did not replace exactly one independent physical backing")
      runScope (pure ()) $ \compiler ->
        scopedEnsureWorld compiler (ExactInputsRequest firstRoot (ResidentExactInputs first)) >>= requireMiss firstRoot
      runScope (pure ()) $ \compiler -> do
        same <- scopedEnsureWorld compiler (ExactInputsRequest secondRoot (ResidentExactInputs second)) >>= ready secondRoot retained
        unless (same == second) (fail "FIFO evicted its newly admitted World")

  -- Two lane scopes can keep an evicted realization alive. Reacquiring
  -- the same logical root must never transfer either lease to its successor.
  withFixtureEnvironment "TIDEPOOL_RETAINED_ORIGINAL_INPUT_BYTES" (show allowance) $
    withConcurrentCompilerScopes [] $ \runScope -> do
      baseline <- directories
      let onLane action = do
            done <- newEmptyMVar
            bracket (forkFinally (runScope (pure ()) action) (putMVar done))
              (\tid -> killThread tid >> void (readMVar done))
              (const (readMVar done >>= either throwIO pure))
          acquire compiler root path = scopedEnsureWorld compiler (ExactInputsRequest root (CompleteExactInputs path))
            >>= ready root retained
          held compiler reference = scopedEnsureWorld compiler (ExactInputsRequest firstRoot (ResidentExactInputs reference))
          assertHeld compiler reference = do
            actual <- held compiler reference >>= ready firstRoot retained
            unless (actual == reference) (fail "eviction changed a held World")
      pending <- runScope (pure ()) $ \a -> do
        nested <- try (runScope (pure ()) (const (pure ())))
        case nested of
          Left CompilerTransactionBusy -> pure ()
          _ -> fail "nested compiler transaction could wait on its own session lease"
        original <- acquire a firstRoot firstPath
        oldDirs <- (Set.\\ baseline) <$> directories
        unless (Set.size oldDirs == 1) (fail "first borrower did not own one World backing")
        fresh <- onLane $ \b -> do
          assertHeld b original
          _ <- onLane $ \c -> acquire c secondRoot secondPath
          replacement <- onLane $ \c -> acquire c firstRoot firstPath
          when (replacement == original) (fail "independent reacquisition did not replace the World")
          assertHeld b original
          pure replacement
        assertHeld a original
        let repeatPath = work </> "unchanged.cbor"
        BS.writeFile repeatPath (encode (TList [TString "TPCWSUCC6",TBytes receipt,TList [],TList [],TList [],TList [],noInputs]))
        repeated <- scopedEnsureWorld a (ExactInputsRequest firstRoot
          (SuccessorExactInputs firstRoot original repeatPath)) >>= ready firstRoot retained
        unless (repeated == original) (fail "no-op successor displaced a held realization")
        attempted <- held a fresh
        unless (attempted == ExactInputsRejected InvalidRealization)
          (fail ("lease migrated to another realization of the same root: " ++ show attempted))
        assertHeld a original
        materialized <- (Set.\\ baseline) <$> directories
        unless (Set.size materialized == 2 && oldDirs `Set.isSubsetOf` materialized)
          (fail "eviction unlinked an active backing before the final borrower left")
        pure (materialized Set.\\ oldDirs)
      remaining <- (Set.\\ baseline) <$> directories
      unless (remaining == pending) (fail "final borrower did not retire precisely the evicted World")

data WorldRecoveryCase
  = HealthyWorldRecovery | PropagatedWorldRecovery | SwallowedWorldRecovery
  | ReplacedWorldRecovery | CancelledWorldRecovery
  | PropagatedWorldPoison | SwallowedWorldPoison | ReplacedWorldPoison
  deriving (Eq, Show)

data WorldRecoveryFailure = WorldGuardedFailure | WorldCleanupFailure | WorldReplacementFailure
  deriving (Eq, Show)
instance Exception WorldRecoveryFailure

-- Acquire an actual active-only World, then fail through the resident owner's
-- existing guarded operation/recovery seam. Its sole materialization must stay
-- in custody after failed recovery, even when the operation failure was caught.
worldRecoveryCustody :: IO ()
worldRecoveryCustody = withCapturedWorldContext $ \handles work producer profile parcel _ ->
  forM_ [HealthyWorldRecovery,PropagatedWorldRecovery,SwallowedWorldRecovery
    ,ReplacedWorldRecovery,CancelledWorldRecovery,PropagatedWorldPoison
    ,SwallowedWorldPoison,ReplacedWorldPoison] $ \mode -> do
    createDirectory (work </> show mode)
    directory <- canonicalizePath (work </> show mode)
    let marker = BS8.pack (show mode)
        poisoned = mode `elem` [PropagatedWorldPoison,SwallowedWorldPoison,ReplacedWorldPoison]
        directories = Set.fromList . filter ("world." `isPrefixOf`) <$> listDirectory directory
        requireOriginal completed = case completionResult completed of
          BodyFailed failure
            | poisoned && fromException failure == Just CompilerTransactionPoisoned -> pure ()
            | not poisoned && fromException failure == Just WorldGuardedFailure -> pure ()
          _ -> fail ("guarded World failure lost its original cause: " ++ show mode)
    (packet,_) <- writeWorldCellAdmissionPacketWithSources handles directory producer profile parcel
      [("recovery-proof.txt",marker)]
    facts <- newExactInputOwner >>= \owner -> readWorldInputsWithOwner owner packet
    unless ([bytes | root <- worldSourceRoots (worldInputsSources facts)
        , Just bytes <- [Map.lookup "recovery-proof.txt" (worldSourceFiles root)]] == [marker])
      (fail "World recovery control lost its captured source proof")
    withFixtureEnvironment "TIDEPOOL_RETAINED_ORIGINAL_INPUT_BYTES" "0" $
      withRootedCompilerEnvironment directory $ withQuietStdout $
        withResidentCompilerScopes [] $ \runScope -> do
          backingRef <- newIORef Nothing
          cleanupCalls <- newIORef (0 :: Int)
          let recovery = do
                modifyIORef' cleanupCalls (+1)
                case mode of
                  HealthyWorldRecovery -> pure ()
                  CancelledWorldRecovery -> throwIO ThreadKilled
                  _ | poisoned -> fail "unsettled interpreter retirement was retried"
                  _ -> throwIO WorldCleanupFailure
          (completed,diagnostics) <- captureDiagnostics $ captureCompletion $
            runScope recovery $ \compiler -> do
              before <- directories
              admitted <- scopedEnsureWorld compiler
                (ExactInputsRequest (worldInputsIdentity facts) (CompleteExactInputs packet))
              case admitted of
                ExactInputsReady actual _ (WorldActiveOnly (WorldStorageAllowanceExceeded required 0))
                  | actual == worldInputsIdentity facts && required > 0 -> pure ()
                other -> fail ("recovery custody control was not active-only: " ++ show other)
              after <- directories
              backing <- case Set.toList (after Set.\\ before) of
                [child] -> pure (directory </> child)
                _ -> fail "World recovery control did not acquire one exact physical backing"
              children <- listDirectory backing
              unless (children == ["products"]) (fail "World recovery acquired unexpected scratch inputs")
              -- A real pending product must survive failed recovery even
              -- though captured inputs have no filesystem representation.
              BS.writeFile (backing </> "products" </> "recovery-proof.txt") marker
              writeIORef backingRef (Just backing)
              failed <- captureCompletion (scopedRunGhc compiler (liftIO $
                if poisoned then throwIO CompilerTransactionPoisoned else throwIO WorldGuardedFailure) :: IO ())
              requireOriginal failed
              unless (null (completionFailures failed))
                (fail "guarded World operation duplicated scope-owned recovery reporting")
              if mode == HealthyWorldRecovery then scopedRunGhc compiler (pure ()) else do
                later <- try (scopedRunGhc compiler (pure ())) :: IO (Either CompilerTransactionFailure ())
                unless (case later of Left CompilerTransactionFailed -> True; _ -> False)
                  (fail "failed World recovery resumed its compiler phase")
              case mode of
                HealthyWorldRecovery -> pure ()
                SwallowedWorldRecovery -> pure ()
                SwallowedWorldPoison -> pure ()
                ReplacedWorldRecovery -> throwIO WorldReplacementFailure
                ReplacedWorldPoison -> throwIO WorldReplacementFailure
                _ -> finishCompletion failed
          backing <- readIORef backingRef >>= maybe (fail "World recovery lost its exact backing path") pure
          alive <- doesDirectoryExist backing
          let healthy = mode == HealthyWorldRecovery
          unless (alive /= healthy) (fail ("World recovery made the wrong physical release: " ++ show mode))
          when alive $ do
            bytes <- BS.readFile (backing </> "products" </> "recovery-proof.txt")
            unless (bytes == marker) (fail "failed World recovery changed its retained physical backing")
          let owners = counterValues "worlds.backing_realization_owners" diagnostics
              retained = counterValues "worlds.retained_worlds" diagnostics
          unless (not (null owners) && head owners == 1
              && not (null retained) && all (== 0) retained)
            (fail "World recovery control did not observe its actual sole nonresident owner")
          case completionResult completed of
            BodySucceeded () | healthy -> pure ()
            BodyAbortedByCleanup | mode `elem` [SwallowedWorldRecovery,SwallowedWorldPoison] -> pure ()
            BodyFailed failure | mode `elem` [ReplacedWorldRecovery,ReplacedWorldPoison]
              , fromException failure == Just WorldReplacementFailure -> pure ()
            _ | mode `elem` [PropagatedWorldRecovery,CancelledWorldRecovery,PropagatedWorldPoison] ->
                  requireOriginal completed
            _ -> fail ("World recovery replaced or swallowed its primary failure: " ++ show mode)
          case completionFailures completed of
            [] | healthy -> pure ()
            [failure] | cleanupStage failure == CompilerScopeRestore ->
              unless (if poisoned then fromException (cleanupException failure) == Just CompilerTransactionPoisoned
                else if mode == CancelledWorldRecovery then fromException (cleanupException failure) == Just ThreadKilled
                else fromException (cleanupException failure) == Just WorldCleanupFailure)
                (fail "World settlement lost its actual unrecovered cleanup cause")
            _ -> fail "World settlement duplicated or discarded recovery cleanup evidence"
          when (mode == CancelledWorldRecovery) $
            unless (case completionAsync completed of
              Just failure -> fromException failure == Just ThreadKilled
              _ -> False) (fail "interrupted World recovery lost cancellation identity")
          calls <- readIORef cleanupCalls
          unless (calls == (if poisoned then 0 else 1)) (fail "World recovery retried or skipped its actual cleanup")
          later <- try (runScope (pure ()) (\compiler -> scopedRunGhc compiler (pure ())))
            :: IO (Either CompilerTransactionFailure ())
          unless (if healthy then case later of Right () -> True; _ -> False
            else case later of Left CompilerTransactionPoisoned -> True; _ -> False)
            (fail "World recovery changed later resident admission")

-- The Context fixture's logical roots and captured bytes stay genuine. Only
-- the transport restoration's profile field is rebound to the rooted service
-- profile, and its owned acquisition is resealed as production DATA endpoints.
writeWorldCellAdmissionPacket
  :: IORef [Handle] -> FilePath -> BS.ByteString -> BS.ByteString -> BS.ByteString
  -> IO (FilePath,BS.ByteString)
writeWorldCellAdmissionPacket handles work producer profile parcelBytes =
  writeWorldCellAdmissionPacketWithSources handles work producer profile parcelBytes []

captureWorldSourceFiles :: FilePath -> FilePath -> IO [(BS.ByteString,BS.ByteString)]
captureWorldSourceFiles root directory = do
  children <- listDirectory directory
  fmap concat $ forM children $ \name -> do
    let path = directory </> name
    nested <- doesDirectoryExist path
    if nested then captureWorldSourceFiles root path
    else if takeExtension path == ".hs" then do
      bytes <- BS.readFile path
      pure [(BS8.pack (makeRelative root path),bytes)]
    else pure []

writeWorldCellAdmissionPacketWithSources
  :: IORef [Handle] -> FilePath -> BS.ByteString -> BS.ByteString -> BS.ByteString
  -> [(BS.ByteString,BS.ByteString)] -> IO (FilePath,BS.ByteString)
writeWorldCellAdmissionPacketWithSources handles work producer profile parcelBytes extraSources =
  writeWorldCellAdmissionPacketOmittingSources handles work producer profile parcelBytes extraSources []

writeWorldCellAdmissionPacketOmittingSources
  :: IORef [Handle] -> FilePath -> BS.ByteString -> BS.ByteString -> BS.ByteString
  -> [(BS.ByteString,BS.ByteString)] -> [FilePath] -> IO (FilePath,BS.ByteString)
writeWorldCellAdmissionPacketOmittingSources handles work producer profile parcelBytes extraSources omitted =
  writeWorldCellAdmissionPacketEditingSources handles work producer profile parcelBytes extraSources omitted []

writeWorldCellAdmissionPacketEditingSources
  :: IORef [Handle] -> FilePath -> BS.ByteString -> BS.ByteString -> BS.ByteString
  -> [(BS.ByteString,BS.ByteString)] -> [FilePath] -> [(BS.ByteString,BS.ByteString)] -> IO (FilePath,BS.ByteString)
writeWorldCellAdmissionPacketEditingSources handles work producer profile parcelBytes extraSources omitted replacements = do
  (primary,association,base,durable,contextBlocks,lexical) <- worldParcel parcelBytes
  acquisition <- sealWorldParcel handles (TList durable)
  (_,emptyBinding,emptyBase,_,emptyBlocks,_) <- fixture "world-context-blocks" [TBytes producer] >>= worldParcel
  unless (null emptyBase) (fail "empty compiler primary fixture published rows")
  pairs <- reachable [association,emptyBinding,lexical] (contextBlocks ++ emptyBlocks)
  captured <- forM ["CacheEven.hs","CacheEven.hs-boot","CacheOdd.hs","CacheEntry.hs"] $ \name -> do
    body <- BS.readFile ("test-source-boot/fixtures" </> name)
    pure (BS8.pack name,body)
  libraryRoot <- lookupEnv "TIDEPOOL_PRELUDE_DIR" >>= maybe
    (fail "missing declared renderer source resource") pure
  library <- captureWorldSourceFiles libraryRoot libraryRoot
  let available = [(name,body) | (name,body) <- captured ++ library ++ extraSources
        , BS8.unpack name `notElem` omitted]
  forM_ replacements $ \(name,_) -> unless (length (filter ((== name) . fst) available) == 1)
    (fail "source replacement requires one actual captured file")
  let changed = Map.fromList replacements
      capturedFiles = sortOn fst [(name,Map.findWithDefault body name changed) | (name,body) <- available]
      word32 value = BS.pack [fromIntegral (value `div` (256 ^ power)) | power <- [0..3 :: Int]]
      frame bytes = word32 (BS.length bytes) <> bytes
      sources = "TPCSRC01" <> frame "world-stage-source" <> word32 1 <> word32 (length capturedFiles)
        <> foldMap (\(name,body) -> frame name <> frame body) capturedFiles
      sourcePath = work </> "world-admission-sources.bin"
      text = TString . T.pack
      blocks values = TList [TList [TBytes cid,TBytes body] | (cid,body) <- values]
      visibility root = encode (TList [TString "TPCWBIND4",TInt 0,TBytes root])
      restoration = encode (TList [TString "TPCWREST",TInt 6,TBytes primary,TBytes (SHA.hash sources)
        ,TBytes producer,TBytes profile,TInt 0,TBytes association,TBytes emptyBinding,TBytes lexical])
      packet = TList [TString "TPCWORLD",TInt 6,TBytes restoration,text sourcePath,TBytes producer
        ,TBytes profile,TList [TList base,TList [],TList []],acquisition,TBytes (visibility emptyBinding)
        ,TBytes association,blocks pairs]
  BS.writeFile sourcePath sources
  let path = work </> "world-admission.cbor"
  BS.writeFile path (encode packet)
  pure (path,primary)
  where
    fixture operation arguments = do
      path <- issueCodecFixturePacket work (operation ++ ".cbor") (encode
        (TList [TString "TPCODECFIXTURE1",TString (T.pack operation),TList arguments]))
      BS.readFile path
    worldParcel bytes = case deserialiseFromBytes decodeTerm (BL.fromStrict bytes) of
      Right (remaining,TList [TBytes primary,TBytes association,TList rows,TList durable,TList pairs,TBytes lexical])
        | BL.null remaining -> do
            blocks <- forM pairs $ \entry -> case entry of
              TList [TBytes cid,TBytes body] -> pure (cid,body)
              _ -> fail "world fixture omitted its block array"
            pure (primary,association,rows,durable,blocks,lexical)
      _ -> fail "world fixture needs actual Context/association roots, rows, owned bytes and blocks"
    sealWorldParcel owners (TList [TString "TPCWORLDFIXTUREBYTES2",TList arenas,TList images]) = do
      live <- forM arenas $ \entry -> case entry of
        TList [TString path,extent] -> do
          amount <- unsigned extent
          bytes <- BS.readFile (T.unpack path)
          unless (toInteger (BS.length bytes) == amount) (fail "world fixture arena extent drifted")
          mask $ \_ -> do
            (handle,endpoint) <- acquireSealedInputBytes bytes
            modifyIORef' owners (handle:)
            pure (TList [TString (T.pack endpoint),extent])
        _ -> fail "world fixture needs exact durable arena DATA"
      pure (TList [TString "continue-originals",TList live,TList images])
    sealWorldParcel _ _ = fail "world fixture bytes were not explicitly DATA before resealing"
    reachable roots pairs = do
      let available = Map.fromList pairs
          visit seen [] = pure seen
          visit seen (cid:rest) | Set.member cid seen = visit seen rest
          visit seen (cid:rest) = case Map.lookup cid available of
            Nothing -> fail "genuine world fixture omitted a reachable block"
            Just body -> decode body >>= \term -> visit (Set.insert cid seen) (links term ++ rest)
      selected <- visit Set.empty roots
      pure (Map.toAscList (Map.restrictKeys available selected))
    links (TTagged 42 (TBytes bytes)) | not (BS.null bytes),BS.head bytes == 0 = [BS.tail bytes]
    links (TList values) = concatMap links values
    links (TMap values) = concatMap (\(key,value) -> links key ++ links value) values
    links _ = []
    unsigned (TInt value) | value >= 0 = pure (toInteger value)
    unsigned (TInteger value) | value >= 0 = pure value
    unsigned _ = fail "world fixture extent must be unsigned"

decodeWorldArgs :: [RequestField] -> IO WorkerRequest
decodeWorldArgs fields = case workerRequestFromArgv (workerArgv fields) of
  Right (Just request) -> pure request
  other -> fail ("invalid held world admission fixture: " ++ show other)

encode :: Term -> BS.ByteString
encode = toStrictByteString . encodeTerm

decode :: BS.ByteString -> IO Term
decode bytes = case deserialiseFromBytes decodeTerm (BL.fromStrict bytes) of
  Right (remaining,term) | BL.null remaining -> pure term
  _ -> fail "world fixture term has trailing or malformed bytes"

rawWorldHex :: String -> IO BS.ByteString
rawWorldHex [] = pure BS.empty
rawWorldHex (a:b:rest) = case readHex [a,b] of
  [(byte,"")] -> BS.cons byte <$> rawWorldHex rest
  _ -> fail "world producer has malformed SHA"
rawWorldHex _ = fail "world producer has an odd SHA length"

compilerTimingControl :: IO ()
compilerTimingControl = bracket
  ((,) <$> lookupEnv "TIDEPOOL_TIMING_SUMMARY" <*> lookupEnv "TIDEPOOL_TIMING")
  (\(summary,detail) -> maybe (unsetEnv "TIDEPOOL_TIMING_SUMMARY") (setEnv "TIDEPOOL_TIMING_SUMMARY") summary
    >> maybe (unsetEnv "TIDEPOOL_TIMING") (setEnv "TIDEPOOL_TIMING") detail) $ \_ -> do
  setEnv "TIDEPOOL_TIMING_SUMMARY" "1"
  unsetEnv "TIDEPOOL_TIMING"
  let primary = InterfaceInputMissing ("main","CompilerTimingPrimary")
      measured action = withCompilerTiming WorldStage $ \work -> do
        countCompilerWork work PassiveCandidates 7
        measureCompilerTimingPhase work Projection $
          measureCompilerTimingPhase work NativeCallbackWait action
      cases :: [(IO (Either String ()), Either InterfaceInputFailure (Either String ()))]
      cases = [(pure (Right ()),Right (Right ()))
              ,(pure (Left "controlled refusal"),Right (Left "controlled refusal"))
              ,(throwIO primary,Left primary)]
  forM_ cases $ \(action,expected) -> do
    (actual,rows) <- captureDiagnostics (try (measured action))
    unless (actual == expected && length [() | line <- lines rows
        , "tidepool-compiler-summary " `isPrefixOf` line] == 1
        && "\"PassiveCandidates\":7" `isInfixOf` rows
        && "\"NativeCallbackWait\":{\"calls\":1" `isInfixOf` rows
        && "\"phases_inclusive\":true" `isInfixOf` rows
        && not ("tidepool-timing-detail " `isInfixOf` rows))
      (fail "aggregate compiler timing changed the typed outcome or lost its bounded summary")
    fired <- newIORef False
    (faulted,_) <- captureDiagnostics $ try $
      withDiagnosticWriteFault "tidepool-compiler-summary " fired
        (ioError (userError "optional compiler summary write failed")) (measured action)
    reached <- readIORef fired
    unless (faulted == expected && reached)
      (fail "optional compiler summary failure replaced the action outcome")
  entered <- newIORef (0 :: Int)
  _ <- captureDiagnostics $ withCompilerTiming WorldStage $ \work ->
    measureCompilerTimingPhase work Projection $ do
      atomicModifyIORef' entered (\count -> (count+1, ()))
      pure (error "measurement forced a lazy compiler product" :: ())
  entries <- readIORef entered
  unless (entries == 1) (fail "compiler measurement replayed its action")
  (_,concurrentRows) <- captureDiagnostics $ withCompilerTiming WorldStage $ \work -> do
    completions <- forM [1..32 :: Int] $ \_ -> do
      done <- newEmptyMVar
      _ <- forkFinally (measureCompilerTimingPhase work PhasePreparation (pure ())) (putMVar done)
      pure done
    mapM_ (takeMVar >=> either throwIO pure) completions
  unless ("\"PhasePreparation\":{\"calls\":32" `isInfixOf` concurrentRows)
    (fail "concurrent compiler phase accumulation lost a completed action")
  (cancelled,rows) <- captureDiagnostics
    (try (measured (throwIO ThreadKilled)) :: IO (Either AsyncException (Either String ())))
  unless (cancelled == Left ThreadKilled && null rows)
    (fail "compiler measurement swallowed cancellation or performed optional cancellation work")
  unsetEnv "TIDEPOOL_TIMING_SUMMARY"
  (disabled,disabledRows) <- captureDiagnostics (measured (pure (Right () :: Either String ())))
  unless (disabled == Right () && null disabledRows)
    (fail "disabled compiler timing emitted diagnostics or changed its action")

validationTimingControl :: IO ()
validationTimingControl = do
  (minimalResult,minimalLog) <- bracket
    ((,) <$> lookupEnv "TIDEPOOL_TIMING_SUMMARY" <*> lookupEnv "TIDEPOOL_TIMING")
    (\(summary,detail) -> maybe (unsetEnv "TIDEPOOL_TIMING_SUMMARY") (setEnv "TIDEPOOL_TIMING_SUMMARY") summary
      >> maybe (unsetEnv "TIDEPOOL_TIMING") (setEnv "TIDEPOOL_TIMING") detail)
    $ \_ -> do
      setEnv "TIDEPOOL_TIMING_SUMMARY" "1"
      unsetEnv "TIDEPOOL_TIMING"
      enabled <- readSummaryTimingEnabled
      captureDiagnostics (withValidationTiming enabled "exact_scope" "explicit_scope_validation"
        (pure [("scope_count",1)]) (pure (Right ())))
  unless (minimalResult == Right () && length [() | line <- lines minimalLog
      , "tidepool-validation " `isPrefixOf` line] == 1
      && not ("tidepool-timing-detail " `isInfixOf` minimalLog))
    (fail "minimal timing summary omitted its validation row or enabled detailed events")
  withTiming $ do
    let run :: IO (Either String ()) -> IO (Either String (),String)
        run action = captureDiagnostics
          (withValidationTiming True "exact_scope" "checked_receipt_publication"
            (pure [("scope_count",1),("input_count",2),("observed_file_count",3),("observed_bytes",17)]) action)
    (accepted,acceptedLog) <- run (pure (Right ()))
    (refused,refusedLog) <- run (pure (Left "controlled refusal"))
    let primary = InterfaceInputMissing ("main", "ValidationTimingPrimary")
    (thrown,exceptionLog) <- captureDiagnostics
      (try (withValidationTiming True "exact_scope" "checked_receipt_publication"
        (pure []) (throwIO primary)) :: IO (Either InterfaceInputFailure (Either String ())))
    unless (accepted == Right () && refused == Left "controlled refusal"
        && thrown == Left primary)
      (fail "validation timing changed a validation result or swallowed its exception")
    let cases :: [(IO (Either String ()), Either InterfaceInputFailure (Either String ()))]
        cases = [(pure (Right ()),Right (Right ()))
                ,(pure (Left "controlled refusal"),Right (Left "controlled refusal"))
                ,(throwIO primary,Left primary)]
        timed counts action = withValidationTiming True "exact_scope" "checked_receipt_publication" counts action
    forM_ cases $ \(action,expected) -> do
      countFired <- newIORef False
      (observed,countLog) <- captureDiagnostics $ try $
        timed (writeIORef countFired True >> ioError (userError "optional count observation failed")) action
      countReached <- readIORef countFired
      unless (observed == expected && countReached && "\"counts\":{}" `isInfixOf` countLog)
        (fail "optional count observation failure changed the validation result or omitted its row")
      -- Force a malformed optional count through the real formatter, after
      -- the IO count action succeeds; neither phase can replace the body.
      formatFired <- newIORef False
      (formatted,formatLog) <- captureDiagnostics $ try $
        timed (writeIORef formatFired True >> pure [("scope_count",error "optional count formatting failed")]) action
      formatReached <- readIORef formatFired
      unless (formatted == expected && formatReached && null formatLog)
        (fail "validation row formatting replaced the action result")
      writeFired <- newIORef False
      (written,_) <- captureDiagnostics $ try $
        withDiagnosticWriteFault "tidepool-validation " writeFired
          (ioError (userError "optional validation row write failed")) $
          timed (pure [("scope_count",1)]) action
      writeReached <- readIORef writeFired
      unless (written == expected && writeReached)
        (fail "validation row write replaced the action result")
      cancelledCountFired <- newIORef False
      (cancelledCounts,_) <- captureDiagnostics
        (try (timed (writeIORef cancelledCountFired True >> throwIO ThreadKilled) action)
          :: IO (Either AsyncException (Either String ())))
      cancelledCountReached <- readIORef cancelledCountFired
      unless (cancelledCounts == Left ThreadKilled && cancelledCountReached)
        (fail "optional count observation swallowed new cancellation")
      cancelledWriteFired <- newIORef False
      (cancelledWrite,_) <- captureDiagnostics
        (try (withDiagnosticWriteFault "tidepool-validation " cancelledWriteFired
          (throwIO ThreadKilled) (timed (pure [("scope_count",1)]) action))
          :: IO (Either AsyncException (Either String ())))
      cancelledWriteReached <- readIORef cancelledWriteFired
      unless (cancelledWrite == Left ThreadKilled && cancelledWriteReached)
        (fail "validation row write swallowed new cancellation")
    cancelledCountFired <- newIORef False
    cancelledWriteFired <- newIORef False
    (cancelled,cancelledLog) <- captureDiagnostics
      (try (withDiagnosticWriteFault "tidepool-validation " cancelledWriteFired
        (ioError (userError "must not observe a cancelled validation")) $
        timed (writeIORef cancelledCountFired True >> throwIO ThreadKilled) (throwIO ThreadKilled))
        :: IO (Either AsyncException (Either String ())))
    cancelledCountReached <- readIORef cancelledCountFired
    cancelledWriteReached <- readIORef cancelledWriteFired
    unless (cancelled == Left ThreadKilled && not cancelledCountReached
        && not cancelledWriteReached && null cancelledLog)
      (fail "retained validation cancellation performed optional observations")
    let rows logText = filter ("tidepool-validation " `isPrefixOf`) (lines logText)
        allRows = concatMap rows [acceptedLog,refusedLog,exceptionLog]
        has outcome row = ("\"outcome\":\"" ++ outcome ++ "\"") `isInfixOf` row
    unless (length allRows == 3
        && length (filter (has "success") allRows) == 1
        && length (filter (has "refused") allRows) == 1
        && length (filter (has "exception") allRows) == 1
        && all ("\"clock_domain\":\"ghc_monotonic_ns\"" `isInfixOf`) allRows
        && all ("\"start_ns\":" `isInfixOf`) allRows
        && all ("\"end_ns\":" `isInfixOf`) allRows
        && all (\row -> "\"allocated_bytes\":" `isInfixOf` row
            || "\"rts_scope\":\"unavailable\"" `isInfixOf` row) allRows
        && all ("\"invocation_id\":" `isInfixOf`) allRows
        && "\"observed_file_count\":3" `isInfixOf` acceptedLog)
      (fail ("validation timing summary lost a bounded field or terminal outcome: " ++ show allRows))

-- Feed actual owner-emitted diagnostics into the declared consumer. This
-- fixture deliberately executes two cycles in one physical request history;
-- parser controls derive from those events rather than copied wire examples.
worldRejectionDiagnosticBoundaries :: IO ()
worldRejectionDiagnosticBoundaries = do
  let first = "first actual GHC error: could not load selected module\n"
      detail = first ++ concat (replicate 20000 "界😀\n\"\\") ++ "UNRETAINED_FINAL_SENTINEL"
  (_,diagnostics) <- captureDiagnostics
    (emitWorldAcquisitionRejection "world cell demand" "<sealed scaffold>" detail)
  unless (firstLine `isInfixOf` diagnostics
      && "[diagnostic truncated]" `isInfixOf` diagnostics
      && not ("UNRETAINED_FINAL_SENTINEL" `isInfixOf` diagnostics)
      && not ('\xfffd' `elem` diagnostics)
      && BS.length (TE.encodeUtf8 (T.pack diagnostics)) < 25 * 1024)
    (fail "bounded World diagnostics lost their first error, truncation marker or UTF-8 boundary")
  where firstLine = "first actual GHC error: could not load selected module"

data UnclassifiedLoadFault = UnclassifiedLoadFault deriving (Eq, Show)
instance Exception UnclassifiedLoadFault

-- Interrupt the request from a live dependency frontend. No child may
-- outlive the lane or complete work that depends on this module. Exercise
-- both Make's single-worker loop and its parallel pipeline scheduler.
canonicalLoadInterruption :: IO ()
canonicalLoadInterruption = withTiming $ forM_ [1,2] $ \jobs -> withScratch $ \work -> do
  forM_ ["CanonicalSource.hs","CanonicalDependency.hs"] $ \name ->
    copyFile ("test-source-boot/fixtures" </> name) (work </> name)
  grant <- either fail pure (compilerExecutionGrant jobs)
  withConcurrentCompilerScopes [] $ \scopes -> do
    lane <- myThreadId
    entered <- newIORef False
    joined <- newIORef False
    downstream <- newIORef False
    blocked <- newEmptyMVar
    let report line
          | "tidepool-canonical-frontend module=CanonicalDependency" `isPrefixOf` line =
              mask $ \restore -> do
                writeIORef entered True
                stopped <- try $ restore $ do
                  cancelCompilerRequestFromWorker lane
                  -- Only a broken join waits for the watchdog.
                  void (timeout 5000000 (takeMVar blocked))
                case stopped of
                  Left ThreadKilled -> writeIORef joined True >> throwIO ThreadKilled
                  Left other -> throwIO other
                  Right () -> pure ()
          | "tidepool-canonical-frontend module=CanonicalSource" `isPrefixOf` line =
              writeIORef downstream True
          | otherwise = pure ()
        build = scopes (pure ()) $ \compiler ->
          (withCompilerExecutor (const (pure ())) grant >=> finishCompletion) $ \executor ->
            void (scopedCompile compiler (WithCompilerExecution grant executor (PreparedProducts Nothing))
              Set.empty GeneralCompile Nothing (work </> "CanonicalSource.hs") [work] Nothing)
    result <- try (withCompilerDiagnostics report build)
    observed <- mapM readIORef [entered,joined,downstream]
    putMVar blocked ()
    unless (result == Left ThreadKilled && observed == [True,True,False])
      (fail ("Make cancellation jobs=" ++ show jobs
        ++ " (result,entered/joined/downstream)=" ++ show (result,observed)))
    build

-- Fail a real dependency frontend after typechecking, outside the typed target
-- preparation callback. Make's Failed flag must not replace the original cause.
canonicalLoadFailureTransport :: IO ()
canonicalLoadFailureTransport = withTiming $ withScratch $ \work -> do
  forM_ ["CanonicalSource.hs", "CanonicalDependency.hs"] $ \name ->
    copyFile ("test-source-boot/fixtures" </> name) (work </> name)
  let compile = void $ runPipelineSessionSelected (PreparedProducts Nothing) Set.empty
        GeneralCompile Nothing (work </> "CanonicalSource.hs") [work] Nothing
      check :: Exception failure => failure -> (failure -> Bool) -> IO ()
      check failure matches = do
        fired <- newIORef False
        outcome <- try $ withDiagnosticWriteFault
          "tidepool-canonical-frontend module=CanonicalDependency"
          fired (throwIO failure) compile
        reached <- readIORef fired
        unless (reached && either matches (const False) outcome)
          (fail "GHC Make replaced a dependency frontend exception")
  check (InterfaceInputMissing ("main", "ExactFailureOwner"))
    (== InterfaceInputMissing ("main", "ExactFailureOwner"))
  check UnclassifiedLoadFault (== UnclassifiedLoadFault)
  requestOwner <- myThreadId
  cancellationFired <- newIORef False
  cancelled <- try $ withDiagnosticWriteFault
    "tidepool-canonical-frontend module=CanonicalDependency"
    cancellationFired (cancelCompilerRequestFromWorker requestOwner) compile
  cancellationReached <- readIORef cancellationFired
  unless (cancellationReached && either (== ThreadKilled) (const False) cancelled)
    (fail "dependency frontend request cancellation lost ThreadKilled")
  let diagnosticFailure :: Exception failure => IO () -> (failure -> Bool) -> IO ()
      diagnosticFailure reportFailure matches = do
        frontendFired <- newIORef False
        diagnosticFired <- newIORef False
        outcome <- try $ withDiagnosticWriteFault "tidepool-load-failure-origin="
          diagnosticFired reportFailure $
          withDiagnosticWriteFault "tidepool-canonical-frontend module=CanonicalDependency"
            frontendFired (throwIO (InterfaceInputMissing ("main", "ExactFailureOwner"))) compile
        frontendReached <- readIORef frontendFired
        diagnosticReached <- readIORef diagnosticFired
        unless (frontendReached && diagnosticReached && either matches (const False) outcome)
          (fail "failure reporting replaced the primary refusal or swallowed cancellation")
  diagnosticFailure (ioError (userError "secondary diagnostic write failure"))
    (== InterfaceInputMissing ("main", "ExactFailureOwner"))
  diagnosticFailure (throwIO ThreadKilled) (== ThreadKilled)
  forM_ ["tidepool-timing-detail parent=compile phase=ghc_load"
        ,"tidepool-timing phase=ghc_load "] $ \marker -> do
    frontendFired <- newIORef False
    failedObservationFired <- newIORef False
    failedLoad <- try $ withDiagnosticWriteFault marker
      failedObservationFired (throwIO UnclassifiedLoadFault) $
      withDiagnosticWriteFault "tidepool-canonical-frontend module=CanonicalDependency"
        frontendFired (throwIO (InterfaceInputMissing ("main", "ExactFailureOwner"))) compile
    frontendReached <- readIORef frontendFired
    failedObservationReached <- readIORef failedObservationFired
    unless (frontendReached && not failedObservationReached
        && either (== InterfaceInputMissing ("main", "ExactFailureOwner")) (const False) failedLoad)
      (fail "post-load observations ran before the dependency failure was transported")
    successfulObservationFired <- newIORef False
    withDiagnosticWriteFault marker successfulObservationFired
      (throwIO UnclassifiedLoadFault) compile
    successfulObservationReached <- readIORef successfulObservationFired
    unless successfulObservationReached
      (fail "successful load did not reach the diagnostic failure control")
    cancelledObservationFired <- newIORef False
    cancelledObservation <- try $ withDiagnosticWriteFault marker
      cancelledObservationFired (throwIO ThreadKilled) compile
    cancelledObservationReached <- readIORef cancelledObservationFired
    unless (cancelledObservationReached
        && either (== ThreadKilled) (const False) cancelledObservation)
      (fail "successful-load diagnostics swallowed cancellation")
  compile

compilerTimingRoundtrip :: IO ()
compilerTimingRoundtrip = withTiming $ withScratch $ \work -> do
  forM_ ["CanonicalSource.hs","CanonicalDependency.hs"] $ \name ->
    copyFile ("test-source-boot/fixtures" </> name) (work </> name)
  grant <- either fail pure (compilerExecutionGrant 2)
  (_,diagnostics) <- captureDiagnostics $ (withCompilerExecutor (const (pure ())) grant >=> finishCompletion) $ \executor -> do
    let finishFallback owner prepared = do
          cache <- newPreparedBodyCache
          context <- prepareCompilerProjectionContext prepared Map.empty
            (mkModule (stringToUnit "main") (mkModuleName owner)) "__original_projection" [] Nothing
          void $ prepareOriginalProductsForRoots Nothing (pprNativeInputBasis prepared) (Just (pprReuseContext prepared))
            cache Nothing executor Nothing (prHscEnv (pprPipelineResult prepared)) Nothing
            (pprProductInterfaces prepared) context Set.empty (pprModules prepared)
    plain <- runPipelineSessionSelected
      (WithCompilerExecution grant executor (PreparedProducts Nothing)) Set.empty CertifyHomeProductsCompile
      Nothing (work </> "CanonicalSource.hs") [work] Nothing
    finishFallback "CanonicalSource" plain
    effects <- lookupEnv "TIDEPOOL_TEST_EFFECTS_DIR" >>= maybe (fail "missing declared effects") pure
    prelude <- lookupEnv "TIDEPOOL_PRELUDE_DIR" >>= maybe (fail "missing declared prelude") pure
    template <- readFile "test-source-boot/fixtures/TelemetryTypedTemplate.hs"
    let body = unlines
          ["let (telemetryValue,telemetryOther) = ((42 :: Int),(43 :: Int))"
          ,"_ <- pure ()"
          ,"let afterDiscard = telemetryValue + telemetryOther"]
    let flags = hsc_dflags (prHscEnv (pprPipelineResult plain))
    ordered <- analyzeOrderedCellWithFlags flags template body >>= either (fail . show) pure
    source <- either fail pure (prepareTypedSegmentSource (BodyTemplate template) ordered (digest (BS8.pack body))
      [(0,ValuePlacement 1),(1,ValuePlacement 2),(2,ValuePlacement 3)])
    completedBatch <- newIORef Nothing
    let path = work </> "TelemetryTyped.hs"
        plan = preparedTypedSegmentPlan source
        prepare packageSource sources environment admissions segment = do
          batch <- prepareTypedSegmentSessionBindings packageSource sources environment admissions segment (work </> "typed-stage")
          writeIORef completedBatch (Just batch)
          pure (typedSegmentSessionEnvironment batch, typedSegmentSessionGlobals batch,
            typedSegmentSessionInterfaces batch)
    let operations = preparedTypedSegmentOperations source
    scaffold <- issueTypedSegmentScaffold flags source path "TelemetryTyped"
    typed <- runPipelineSessionSelected
      (WithCompilerExecution grant executor
        (WithTypedSegmentPreparation prepare (PreparedSegmentProducts plan Nothing))) Set.empty
      (GeneratedScaffoldCompile scaffold (TypedSegmentCompile plan operations GeneralCompile))
      Nothing path [work,effects,prelude] Nothing
    batch <- readIORef completedBatch >>= maybe (fail "typed producer omitted its actual capture batch") pure
    actualTarget <- case [value | value <- pprModules (preparedSegmentProducts typed)
        , moduleNameString (moduleName (pmModule value)) == "TelemetryTyped"] of
      [value] -> pure value
      _ -> fail "typed capture finalization lacks the unique actual target"
    resolved <- either throwIO pure (resolveTypedSegmentBindings (pmIdentityResolver actualTarget) batch)
    unless (map resolvedTypedItemOrdinal resolved == [0,1,2]
        && map (map bbName . resolvedTypedItemBinders) resolved
          == [["telemetryValue","telemetryOther"],[],["afterDiscard"]])
      (fail "typed capture finalization lost pattern/discard/execution-item correspondence")
    forM_ resolved $ \item -> case (resolvedTypedItemBinders item,resolvedTypedItemInterface item) of
      ([],Nothing) -> pure ()
      (binders,Just interface) -> do
        let (owner,_) = capturedSessionInterface interface
        unless (all ((== moduleNameString (moduleName owner)) . bbModule) binders
            && case capturedSessionInterfaceEvidence interface of Just _ -> True; Nothing -> False)
          (fail "typed capture finalization crossed its actual issued interface")
      _ -> fail "typed capture finalization split capture presence from its issued interface"
    finishFallback "TelemetryTyped" (preparedSegmentProducts typed)
  let logPath = work </> "producer.log"
  writeFile logPath diagnostics
  python <- lookupEnv "TIDEPOOL_TEST_PYTHON" >>= maybe (fail "missing declared Python") pure
  reporter <- lookupEnv "TIDEPOOL_TEST_REUSE_REPORT" >>= maybe (fail "missing declared reuse reporter") pure
  checks <- lookupEnv "TIDEPOOL_TEST_REUSE_REPORT_TESTS" >>= maybe (fail "missing declared reuse checks") pure
  callProcess python [checks,"--producer-log",logPath,"--reporter",reporter]

compilerTaskAttemptHistories :: IO ()
compilerTaskAttemptHistories = do
  grant <- either fail pure (compilerExecutionGrant 3)
  result <- quickCheckWithResult stdArgs {maxSuccess=100,maxSize=8,replay=Just (mkQCGen 710117,0)} $
    forAllShrink (resize 8 (listOf (chooseInt (0,5)))) shrink $ \batches -> ioProperty $ do
      (withCompilerExecutor (const (pure ())) grant >=> finishCompletion) $ \executor -> do
        attempts <- fmap concat $ forM batches $ \count ->
          runCompilerTasksWithAttempt executor
            (\(TaskAttempt issuer ordinal) input -> pure (issuer,ordinal,input))
            (\_ _ -> pure ()) (replicate count "same-owned-input")
        later <- (withCompilerExecutor (const (pure ())) grant >=> finishCompletion) $ \other -> runCompilerTasksWithAttempt other
          (\(TaskAttempt issuer ordinal) _ -> pure (issuer,ordinal))
          (\_ _ -> pure ()) [()]
        issued <- runCompilerTasksWithAttempt executor
          (\_ _ -> newTimingRequestIdentity) (\_ _ -> pure ()) (replicate 30 ())
        let ordinals = [ordinal | (_,ordinal,_) <- attempts]
            issuers = nub [issuer | (issuer,_,_) <- attempts]
            otherIssuer = fst (head later)
        pure $ counterexample (show (batches,attempts,later)) $
          length (nub issued) == length issued
          && ordinals == [0 .. sum batches - 1]
          && length issuers <= 1
          && otherIssuer `notElem` issuers
          && all (\(_,_,input) -> input == "same-owned-input") attempts
  unless (isSuccess result) (fail "compiler task attempt histories reused an execution identity")

-- This fault injector invokes the actual libtest binary. It never derives
-- success from rendered test output; receipt mutations use independently known
-- request/output bytes and paths instead of reproducing the completion decoder.
data IssuerStep = IssueNormally | SelectZeroCases | ProducerError | ReplayCompletion
  | WrongProducer | WrongRequest | WrongPacket | WrongOutput | ChangeOutput
  deriving (Eq, Show, Enum, Bounded)

instance Arbitrary IssuerStep where
  arbitrary = elements [minBound .. maxBound]
  shrink IssueNormally = []
  shrink SelectZeroCases = [IssueNormally]
  shrink _ = [IssueNormally, SelectZeroCases]

fixtureIssuerCountingHistories :: IO ()
fixtureIssuerCountingHistories = withTiming $ withScratch $ \work -> do
  forM_ ["OptionalAnchor.hs", "OptionalSupport.hs", "OptionalWarmer.hs"] $ \name ->
    copyFile ("test-source-boot/fixtures" </> name) (work </> name)
  original <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty GeneralCompile
    Nothing (work </> "OptionalWarmer.hs") [work] Nothing
  fixture <- capturePreparedFixture work original
  writeGenuineCandidateManifestFor ["OptionalAnchor"] work fixture
  term <- readCodecTerm (work </> "module-candidates.cbor")
  graph <- case term of
    TList [_,_,_,_,_,TList [TList (TList [_,TString path]:_),_],_,_] -> pure (T.unpack path)
    _ -> fail "genuine fixture lacks an independently validated graph companion"
  graphBytes <- BS.readFile graph
  let authored = work </> "Tidepool" </> "Session" </> "Lib" </> "G1.hs"
      originalAction = do
        writeGenuineCandidateManifestFor ["OptionalAnchor"] work fixture
        selected <- readModuleCandidates (work </> "module-candidates.cbor") >>= either fail pure
        unless (map candidateModule selected == ["OptionalAnchor"])
          (fail "genuine completion changed requested candidate owners")
      actions =
        [("original", originalAction)
        ,("authored", do
            path <- writeGenuineAuthoredDeclarationScope
              (SessionModule LibMod (Generation 1)) [work] authored work
            scope <- readExactScope path >>= either fail pure
            unless (not (Map.null (scopeModuleInterfaceProofs scope)))
              (fail "authored completion omitted original canonical evidence"))
        ,("codec", do
            path <- writeCandidateCodecFixture work EmptyCandidateInventory
            selected <- readModuleCandidates path >>= either fail pure
            unless (map candidateModule selected == ["Fixture"]
              && all (null . candidateGroups) selected
              && all ((== Nothing) . candidateExecutionSource) selected)
              (fail "empty structural codec changed its group inventory or execution parcel"))]
  createDirectoryIfMissing True (takeDirectory authored)
  writeFile authored "module Tidepool.Session.Lib.G1 where\nfixtureValue :: Int\nfixtureValue = 41\n"
  -- Save a valid old packet receipt. Replaying it into a fresh packet must
  -- refuse even when its original output files remain valid and readable.
  oldPacket <- newPacketDirectory work "prior-codec"
  BS.writeFile (oldPacket </> "request.cbor") (toStrictByteString (encodeTerm
    (TList [TString "TPCODECFIXTURE1", TString "candidate_empty", TList []])))
  _ <- runPacketProducer CodecProducer oldPacket
  copyFile (oldPacket </> "completion.cbor") (work </> "prior-completion.cbor")
  duplicate <- try (void (runPacketProducer CodecProducer oldPacket)) :: IO (Either IOException ())
  case duplicate of Left _ -> pure (); Right _ -> fail "completed packet was issued twice"
  issuer <- lookupEnv "TIDEPOOL_CANDIDATE_FIXTURE_ISSUER" >>= maybe (fail "missing fixture issuer") pure
  python <- lookupEnv "TIDEPOOL_TEST_PYTHON" >>= maybe (fail "missing declared fixture Python") pure
  let wrapper = work </> "faulted-fixture-issuer"
  writeFile wrapper ("#!" ++ python ++ "\n" ++ unlines
    ["import os,sys,subprocess,hashlib,pathlib,time"
    ,"args=sys.argv[1:]"
    ,"issuer=" ++ show issuer
    ,"if '--list' in args: os.execv(issuer,[issuer]+args)"
    ,"packet=pathlib.Path(os.environ['TIDEPOOL_CANDIDATE_FIXTURE_PACKET'])"
    ,"mode=os.environ.get('TIDEPOOL_FIXTURE_FAULT','IssueNormally')"
    ,"receipt=packet/'completion.cbor'"
    ,"if mode=='ProducerError': sys.exit(23)"
    ,"if mode=='SelectZeroCases': os.execv(issuer,[issuer,'--exact','fixture_counting_intentionally_missing','--ignored','--nocapture'])"
    ,"if mode=='ReplayCompletion':"
    ,"    receipt.write_bytes(pathlib.Path(" ++ show (work </> "prior-completion.cbor") ++ ").read_bytes()); sys.exit(0)"
    ,"status=subprocess.call([issuer]+args)"
    ,"if status: sys.exit(status)"
    ,"if mode=='CancelAfterIssuance':"
    ,"    marker=pathlib.Path(" ++ show (work </> "cancel-ready") ++ "); temporary=marker.with_suffix('.ready')"
    ,"    temporary.write_text(str(os.getpid())); temporary.replace(marker); time.sleep(60); sys.exit(0)"
    ,"data=receipt.read_bytes()"
    ,"if mode=='WrongProducer':"
    ,"    for kind in [b'original-products',b'authored-declaration',b'codec']: data=data.replace(kind,kind[:-1]+b'x')"
    ,"elif mode=='WrongRequest': data=data.replace(hashlib.sha256((packet/'request.cbor').read_bytes()).digest(),bytes(32))"
    ,"elif mode=='WrongPacket': data=data.replace(str(packet).encode(),(str(packet)[:-1]+'!').encode())"
    ,"elif mode=='ChangeSharedOutput': (packet.parent/'module-candidates.cbor').write_bytes(b'stale shared output')"
    ,"elif mode=='ChangeSharedCompanion': pathlib.Path(" ++ show graph ++ ").write_bytes(b'changed companion')"
    ,"elif mode=='MissingSharedCompanion': pathlib.Path(" ++ show graph ++ ").unlink()"
    ,"elif mode in ['WrongOutput','ChangeOutput']:"
    ,"    outputs=list(packet.glob('module-candidates.cbor'))+list(packet.glob('**/exact-declaration-scope.cbor'))"
    ,"    for output in outputs:"
    ,"        if mode=='ChangeOutput': output.write_bytes(output.read_bytes()+b'x')"
    ,"        else:"
    ,"            wrong=output.with_name(output.name[:-6]+'x'+output.name[-5:]); wrong.write_bytes(output.read_bytes()); data=data.replace(str(output).encode(),str(wrong).encode())"
    ,"receipt.write_bytes(data)"
    ])
  permissions <- getPermissions wrapper
  setPermissions wrapper permissions {executable=True}
  withFixtureEnvironment "TIDEPOOL_CANDIDATE_FIXTURE_ISSUER" wrapper $ do
    let check step action = withFixtureEnvironment "TIDEPOOL_FIXTURE_FAULT" (show step) $ do
          before <- BS.readFile (work </> "module-candidates.cbor")
          outcome <- try action :: IO (Either IOException ())
          unless (either (const (step /= IssueNormally)) (const (step == IssueNormally)) outcome)
            (fail ("fixture completion acceptance mismatch at " ++ show step
              ++ ": " ++ either (take 256 . show) (const "unexpected successful delivery") outcome))
          when (step /= IssueNormally) $ do
            after <- BS.readFile (work </> "module-candidates.cbor")
            selected <- readModuleCandidates (work </> "module-candidates.cbor") >>= either fail pure
            unless (after == before && map candidateModule selected == ["OptionalAnchor"])
              (fail "refused issuer changed retained candidate output")
    check SelectZeroCases (writeGenuineCandidateManifestFor ["NeverCapturedByFixture"] work fixture)
    -- Fixed matrix proves positive, zero-selection, error and bound-identity
    -- controls through each real producer and its actual Haskell consumer.
    forM_ actions $ \(name, action) -> do
      forM_ [minBound .. maxBound] $ \step -> check step action
      let marker = work </> "cancel-ready"
      exists <- doesFileExist marker
      when exists (removeFile marker)
      withFixtureEnvironment "TIDEPOOL_FIXTURE_FAULT" "CancelAfterIssuance" $ do
        done <- newEmptyMVar
        let describe = either (take 1024 . show) (const "completed normally")
            await = do
              seen <- doesFileExist marker
              unless seen $ tryReadMVar done >>= \case
                Just result -> fail ("fixture issuer exited before the cancellation marker at "
                  ++ name ++ ": " ++ describe result)
                Nothing -> threadDelay 10000 >> await
        -- Authored packets boot an owned compiler and finish a full issuance
        -- before the wrapper publishes its marker. Give cold start the same
        -- minute as the other compiler handshakes. This is only a watchdog.
        bracket (forkFinally action (putMVar done)) killThread $ \_ -> do
          ready <- timeout 60000000 await
          unless (ready == Just ()) (fail ("fixture issuer never reached cancellation marker at " ++ name))
        outcome <- takeMVar done
        unless (either (\problem -> fromException problem == Just ThreadKilled) (const False) outcome)
          (fail ("fixture cancellation did not propagate at " ++ name ++ ": " ++ describe outcome))
        pid <- readFile marker
        gone <- timeout 5000000 (let await = doesDirectoryExist ("/proc" </> pid) >>= \alive ->
                                       when alive (threadDelay 1000 >> await) in await)
        unless (gone == Just ()) (fail ("cancelled fixture subprocess survived cleanup: " ++ pid))
      putStrLn ("fixture completion controls: " ++ name ++ " passed")
    withFixtureEnvironment "TIDEPOOL_FIXTURE_FAULT" "ChangeSharedOutput" $ do
      writeGenuineCandidateManifestFor ["OptionalAnchor"] work fixture
      selected <- readModuleCandidates (work </> "module-candidates.cbor") >>= either fail pure
      unless (map candidateModule selected == ["OptionalAnchor"])
        (fail "candidate delivery reopened the changed shared manifest instead of its completed snapshot")
    forM_ ["ChangeSharedCompanion", "MissingSharedCompanion"] $ \mode -> do
      withFixtureEnvironment "TIDEPOOL_FIXTURE_FAULT" mode $ do
        outcome <- try originalAction :: IO (Either IOException ())
        case outcome of
          Left _ -> pure ()
          Right _ -> fail ("independent candidate graph validation accepted " ++ mode)
      BS.writeFile graph graphBytes
    withFixtureEnvironment "TIDEPOOL_FIXTURE_FAULT" "IssueNormally" $
      forM_ [OriginalProductsProducer, AuthoredDeclarationProducer, CodecProducer] $ \producer -> do
        packet <- newPacketDirectory work "malformed-request"
        BS.writeFile (packet </> "request.cbor") (BS.singleton 0)
        outcome <- try (void (runPacketProducer producer packet)) :: IO (Either IOException ())
        exists <- doesFileExist (packet </> "completion.cbor")
        unless (either (const True) (const False) outcome && not exists)
          (fail ("failed producer issued completion: " ++ show producer))
    -- Histories mix issuance, fresh zero-selection and replay while old genuine
    -- candidate bytes stay available. The oracle is simply actual issuance iff
    -- IssueNormally; shrinking preserves the sequence of requested operations.
    result <- quickCheckWithResult stdArgs {maxSuccess=30,maxSize=8,replay=Just (mkQCGen 20261009,0)} $
      forAllShrink (resize 8 (listOf arbitrary)) shrink $ \steps -> ioProperty $ do
        forM_ steps $ \step -> check step (snd (last actions))
        pure (tabulate "issuer history operations" (map show steps) (counterexample (show steps) True))
    unless (isSuccess result) (fail "fixture completion histories failed")
  putStrLn "fixture completion: 27 producer controls, stale global request refusal, completed snapshot delivery, 2 companion refusals, 3 actual producer errors, 3 cancellations, 30 generated histories passed"

withFixtureEnvironment :: String -> String -> IO a -> IO a
withFixtureEnvironment name value action = bracket (lookupEnv name)
  (maybe (unsetEnv name) (setEnv name)) (\_ -> setEnv name value >> action)

-- These enter the production pre-GHC admission owner with a deliberately
-- unreadable profile. Partial boot metadata must refuse before any profile or
-- compiler input is opened; it cannot silently downgrade to observation.
compilerServiceBootBoundaries :: IO ()
compilerServiceBootBoundaries = bracket
  (traverse (\name -> (name,) <$> lookupEnv name) names)
  (mapM_ (\(name,value) -> maybe (unsetEnv name) (setEnv name) value)) $ \_ -> do
    mapM_ unsetEnv names
    void readCompilerPackageBoot
    requireObservationPackageEnvironment
    forM_ [selected | name <- names, selected <- [[name],filter (/= name) names]] $ \selected -> do
      mapM_ unsetEnv names
      forM_ selected $ \name -> setEnv name (if name == head names then "/unavailable/compiler-profile" else replicate 64 '0')
      requireUserError "partial compiler service boot"
        "compiler service boot fields must be supplied together" readCompilerPackageBoot
      requireUserError "rooted metadata cannot become an observation"
        "package profile observation cannot inherit compiler service boot fields"
        requireObservationPackageEnvironment
    mapM_ unsetEnv names
    -- Observe the real producer, with adversarial raw UnitInfo metadata. This
    -- proves the qualifier receives the consumed spelling; it does not issue
    -- a rooted service profile from this test-only metadata alteration.
    withScratch $ \work -> do
      createDirectoryIfMissing True (work </> "mutable" </> "subdir")
      createDirectory (work </> "modules")
      createSymbolicLink (work </> "mutable" </> "subdir") (work </> "alias")
      createSymbolicLink (work </> "modules") (work </> "mutable" </> "modules")
      let raw = work </> "alias" </> ".." </> "modules"
      target <- canonicalizePath raw
      unless (raw /= target) (fail "package profile alias control did not change spelling")
      libdir <- lookupEnv "TIDEPOOL_GHC_LIBDIR" >>= maybe (fail "missing declared GHC libdir") pure
      withResidentCompilerScopes [] $ \runScope -> runScope (pure ()) $ \scope ->
        scopedRunGhc scope $ do
          env <- getSession
          let replace unit = unit
                { unitImportDirs=[PackageText.pack raw],unitLibraryDirs=[PackageText.pack raw]
                , unitLibraryDynDirs=[PackageText.pack raw],unitIncludeDirs=[PackageText.pack raw] }
              units = (hsc_units env) {unitInfoMap=mapUniqMap replace (unitInfoMap (hsc_units env))}
              observed = env {hsc_unit_env=ue_setUnits units (hsc_unit_env env)}
          bytes <- liftIO (captureSupportedPackageProfileWith libdir observed)
          liftIO $ unless (BS.take 8 bytes == "TPGHC002" && BS8.pack raw `BS.isInfixOf` bytes
            && not (BS8.pack target `BS.isInfixOf` bytes))
            (fail "supported package profile erased the raw GHC path before qualification")
  where
    names =
      [ "TIDEPOOL_COMPILER_PACKAGE_PROFILE"
      , "TIDEPOOL_COMPILER_PACKAGE_PROFILE_SHA256"
      , "TIDEPOOL_COMPILER_SERVICE_EPOCH"
      , "TIDEPOOL_COMPILER_PACKAGE_SOURCE_ID"
      , "TIDEPOOL_COMPILER_PACKAGE_PROFILE_ID"
      , "TIDEPOOL_COMPILER_WORKER_INSTANCE"
      ]

data PublicationStep
  = RestorePublicationInputs
  | RestorePublicationInput (NonNegative Int)
  | ChangePublicationInput (NonNegative Int)
  | RemovePublicationInput (NonNegative Int)
  deriving Show

instance Arbitrary PublicationStep where
  arbitrary = frequency
    [(2,pure RestorePublicationInputs), (3,RestorePublicationInput <$> arbitrary)
    ,(3,ChangePublicationInput <$> arbitrary), (2,RemovePublicationInput <$> arbitrary)]
  shrink RestorePublicationInputs = []
  shrink (RestorePublicationInput index) = RestorePublicationInput <$> shrink index
  shrink (ChangePublicationInput index) = ChangePublicationInput <$> shrink index
  shrink (RemovePublicationInput index) = RemovePublicationInput <$> shrink index

-- One real compiler cohort supplies both scopes and current source selection.
-- Histories mutate only private issued paths; the model compares raw payloads
-- and absent lookup candidates, independently of the production capture maps.
retainedCompilationPublication :: IO ()
retainedCompilationPublication = withTiming $ withScratch $ \work -> do
  forM_ ["CanonicalSource.hs","CanonicalDependency.hs","CanonicalConsumer.hs"] $ \name ->
    copyFile ("test-source-boot/fixtures" </> name) (work </> name)
  original <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty CertifyHomeProductsCompile
    Nothing (work </> "CanonicalSource.hs") [work] Nothing
  fixture <- capturePreparedFixture work original
  scopePath <- writeGenuineMetadataScope work ["CanonicalSource","CanonicalDependency"] fixture
  retained <- readExactScope scopePath >>= either fail pure
  let emptyRoot = work </> "empty-root"
      source = work </> "CanonicalConsumer.hs"
      includes = [emptyRoot,work]
  createDirectory emptyRoot
  admitted <- admitInspectionScope retained includes []
  prepared <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty
    (ExactScopeCompile GeneralCompile admitted)
    (Just emptySessionScope {ssRoot=work,ssExactScope=Just (scopeManifestPath admitted)})
    source includes Nothing
  compilation <- maybe (fail "publication fixture has no exact completion") pure
    (preparedExactCompilation prepared)
  selected <- maybe (fail "publication fixture has no current source selection") pure
    (compilationSourceSelection compilation)
  let environment = prHscEnv (pprPipelineResult prepared)
      evidence = preparedFreshDependencies prepared
      checked = compilationScope compilation
      observed = nub [scopeManifestPath retained,scopeManifestPath checked]
        ++ map dependencySourcePath (dependencySources evidence)
        ++ map dependencySourcePath (dependencySources (selectedOriginalEvidence selected))
      absent = nub [path | resolution <- dependencyResolutions (selectedOriginalEvidence selected)
        , path <- case dependencyResolutionSelected resolution of
            Nothing -> dependencyResolutionCandidates resolution
            Just chosen -> takeWhile (/= chosen) (dependencyResolutionCandidates resolution)]
      selectedPaths = map dependencySourcePath (dependencySources (selectedOriginalEvidence selected)) ++ absent
      parent = takeDirectory source </> ".exact-compilations"
      receipts = doesDirectoryExist parent >>= \exists -> if exists then listDirectory parent else pure []
      publish env = writeRetainedExactCompilation env retained compilation evidence
  unless (not (null absent) && scopeRequestSha256 retained /= scopeRequestSha256 checked)
    (fail "publication fixture lacks negative candidates or distinct scope manifests")
  forM_ absent $ \path -> doesFileExist path >>= \exists ->
    when exists (fail "publication negative candidate was already present")
  originals <- Map.fromList <$> ((++)
    <$> mapM (\path -> (path,) . Just <$> BS.readFile path) observed
    <*> pure [(path,Nothing) | path <- absent])
  unless (all (isPrefixOf (work ++ "/")) (Map.keys originals))
    (fail "publication mutation escaped its private fixture")
  sourceBytes <- BS.readFile source
  shared <- case [(iface,packages) | (iface,packages,_) <- scopeInterfaces retained
      , any (\(other,_,_) -> exactPath other == exactPath iface) (scopeInterfaces checked)] of
    value:_ -> pure value
    _ -> fail "publication fixture lacks an actual shared interface path"
  verdicts <- newIORef (0::Int,0::Int)
  let remove path = doesFileExist path >>= \exists -> when exists (removeFile path)
      write path = maybe (remove path) (BS.writeFile path)
      restore = mapM_ (uncurry write) (Map.toAscList originals)
      changed value = Just (maybe (BS.singleton 0) (<> BS.singleton 0) value)
      proofRows diagnostics = [line | line <- lines diagnostics
        , "tidepool-timing-detail parent=exact_scope phase=revalidate " `isPrefixOf` line]
      validationRows diagnostics = [line | line <- lines diagnostics
        , "tidepool-validation " `isPrefixOf` line]
      validationLine diagnostics = case validationRows diagnostics of
        [line] -> line
        _ -> ""
      jsonNumber key line = case
          [value | suffix <- tails line, ("\"" ++ key ++ "\":") `isPrefixOf` suffix
            , (value,_) <- reads (drop (length key + 3) suffix)] of
        [value] -> value
        _ -> error ("validation summary lacks numeric " ++ key ++ " field: " ++ line)
      observedCounterRows diagnostics = [line | line <- lines diagnostics
        , "tidepool-count name=hash_bytes.observed_file." `isPrefixOf` line]
      counterNumber line = case [value | field <- words line
          , Just raw <- [stripPrefix "count=" field], (value,_) <- reads raw] of
        [value] -> value
        _ -> error ("invalid observed-file counter: " ++ line)
      measurement variant diagnostics = putStrLn ("publication-proof variant=" ++ variant
        ++ " proofs=" ++ show (length (proofRows diagnostics))
        ++ " wall_ns=" ++ show (sum [read value :: Integer | line <- proofRows diagnostics
              , word <- words line, Just value <- [stripPrefix "wall_ns=" word]])
        ++ " observed_files=" ++ show (length [() | line <- lines diagnostics
              , "tidepool-count name=hash_bytes.observed_file." `isPrefixOf` line]))
      check env current = do
        freshness <- try (revalidateSourceSelectedOriginals selected) :: IO (Either IOException Bool)
        let selectedUnchanged = all (\path -> Map.lookup path current == Map.lookup path originals) selectedPaths
            selectedMissing = any (\source -> Map.lookup (dependencySourcePath source) current == Just Nothing)
              (dependencySources (selectedOriginalEvidence selected))
        unless (case freshness of
            Left failure -> selectedMissing && isDoesNotExistError failure
            Right fresh -> not selectedMissing && fresh == selectedUnchanged)
          (fail "native completion source freshness disagreed with its captured bytes and ordered negative lookups")
        before <- receipts
        (result,diagnostics) <- captureDiagnostics
          (try (publish env) :: IO (Either IOException ()))
        after <- receipts
        let expected = current == originals
            added = filter (`notElem` before) after
        case result of
          Left _ -> do
            unless (not expected && null added) (fail "refused publication exposed a receipt or rejected unchanged inputs")
            modifyIORef' verdicts (\(accepted,refused) -> (accepted,refused+1))
          Right () -> do
            unless (expected && length added == 1) (fail "publication accepted drift or failed to issue one receipt")
            let output = parent </> head added
            snapshot <- BS.readFile (output </> "source.hs")
            receipt <- BS.readFile (output </> "receipt.cbor")
            unless (snapshot == sourceBytes && not (BS.null receipt)) (fail "publication lost its captured source or receipt")
            unless (length (proofRows diagnostics) == 1
                && length (validationRows diagnostics) == 1
                && "\"owner\":\"exact_scope\"" `isInfixOf` validationLine diagnostics
                && "\"reason\":\"retained_receipt_publication\"" `isInfixOf` validationLine diagnostics
                && "\"outcome\":\"success\"" `isInfixOf` validationLine diagnostics
                && jsonNumber "observed_file_count" (validationLine diagnostics)
                    == fromIntegral (length (observedCounterRows diagnostics))
                && jsonNumber "observed_bytes" (validationLine diagnostics)
                    == sum (map counterNumber (observedCounterRows diagnostics))
                && null (counterValues ("hash_bytes.observed_file." ++ exactSha256 (fst shared)) diagnostics)
                && length (counterValues ("hash_bytes.observed_file." ++ scopeRequestSha256 retained) diagnostics) == 1
                && length (counterValues ("hash_bytes.observed_file." ++ scopeRequestSha256 checked) diagnostics) == 1)
              (fail "publication repeated a shared path observation or omitted one of its scopes")
            modifyIORef' verdicts (\(accepted,refused) -> (accepted+1,refused))
        pure ()
      input (NonNegative index) = Map.toAscList originals !! (index `mod` Map.size originals)
      step current operation = do
        next <- case operation of
          RestorePublicationInputs -> restore >> pure originals
          RestorePublicationInput index -> do
            let (path,value) = input index
            write path value
            pure (Map.insert path value current)
          ChangePublicationInput index -> do
            let (path,value) = input index
            write path (changed value)
            pure (Map.insert path (changed value) current)
          RemovePublicationInput index -> do
            let (path,_) = input index
            remove path
            pure (Map.insert path Nothing current)
        check environment next
        pure next
  -- The prior two-proof sequence is an independent full-validation control on
  -- the same issued inputs, environment and publication mechanism.
  (_,separateDiagnostics) <- captureDiagnostics $ do
    revalidateExactScope environment retained >>= either fail pure
    writeCheckedExactCompilation environment compilation evidence
  unless (length (proofRows separateDiagnostics) == 2)
    (fail "separate validation control did not produce two independent terminal proofs")
  measurement "separate" separateDiagnostics
  (_,combinedDiagnostics) <- captureDiagnostics (publish environment)
  measurement "combined" combinedDiagnostics
  let freshOutput = work </> "fresh-retained-output.cbor"
      publicationMarker = work </> "retained-publication-marker"
      freshOutputBytes = BS.pack [12,34,56,78]
      outputSeal = either error id (freshOutputSealsFromWrites [] [(freshOutput,writtenArtifact (captureArtifactBytes freshOutputBytes))])
      publishWithOutput = writeRetainedExactCompilationWithOutputsAndPublication
        environment retained compilation evidence outputSeal
        (PublishCertificate publicationMarker (BS.pack [9,8,7]))
  BS.writeFile freshOutput freshOutputBytes
  beforeOutputPublish <- receipts
  (outputAccepted,outputDiagnostics) <- captureDiagnostics
    (try publishWithOutput :: IO (Either IOException ()))
  afterOutputPublish <- receipts
  markerExists <- doesFileExist publicationMarker
  unless (case outputAccepted of Right () -> markerExists && length afterOutputPublish == length beforeOutputPublish + 1; _ -> False)
    (fail "terminal output proof did not publish exactly after observing a matching fresh output")
  unless (length (counterValues ("hash_bytes.observed_file." ++ digest freshOutputBytes) outputDiagnostics) == 1)
    (fail "terminal output proof omitted or repeated its fresh output observation")
  removeFile publicationMarker
  BS.writeFile freshOutput (BS.pack [0])
  beforeOutputRefusal <- receipts
  (outputRefused,refusalDiagnostics) <- captureDiagnostics
    (try publishWithOutput :: IO (Either IOException ()))
  afterOutputRefusal <- receipts
  markerAfterRefusal <- doesFileExist publicationMarker
  unless (case outputRefused of Left _ -> not markerAfterRefusal && afterOutputRefusal == beforeOutputRefusal; _ -> False)
    (fail "mutated fresh output published a receipt or staged product")
  unless (length (counterValues ("hash_bytes.observed_file." ++ digest (BS.pack [0])) refusalDiagnostics) == 1)
    (fail "refused terminal output proof did not retain its observed mismatch evidence")
  BS.writeFile freshOutput freshOutputBytes
  beforeWriteFailure <- receipts
  bracket (createDirectory publicationMarker) (const (removeDirectory publicationMarker)) $ \_ -> do
    writeFailed <- try publishWithOutput :: IO (Either IOException ())
    afterWriteFailure <- receipts
    unless (case writeFailed of Left _ -> afterWriteFailure == beforeWriteFailure; Right _ -> False)
      (fail "failed certificate write issued a compilation receipt")
  check environment originals
  -- Every issued file and negative candidate must reach the publication owner.
  forM_ (Map.toAscList originals) $ \(path,value) -> bracket (pure ()) (const restore) $ \_ -> do
    write path (changed value)
    check environment (Map.insert path (changed value) originals)
    write path value
    check environment originals
    remove path
    check environment (Map.insert path Nothing originals)
    write path value
  result <- quickCheckWithResult stdArgs {maxSuccess=80,maxSize=20} $ \operations ->
    let selectedSteps = take 20 (operations :: [PublicationStep])
    in classify (any (\case RestorePublicationInputs -> True; _ -> False) selectedSteps) "whole-input restoration"
      $ classify (length selectedSteps > 3) "interacting publication history"
      $ ioProperty $ bracket (restore >> pure ()) (const restore) $ \_ ->
          foldM step originals selectedSteps >> pure True
  unless (isSuccess result) (fail "retained compilation publication histories failed")
  -- A pending fresh Finder observation establishes the cancellation boundary.
  entered <- newEmptyMVar
  blocked <- newEmptyMVar
  finished <- newEmptyMVar
  let finder = hsc_FC environment
      cancelledEnvironment = environment {hsc_FC=finder {lookupFinderCache = \owner -> do
        putMVar entered ()
        takeMVar blocked
        lookupFinderCache finder owner}}
  beforeCancellation <- receipts
  settled <- bracket
    (forkIO $ (try (publish cancelledEnvironment) :: IO (Either SomeException ())) >>= putMVar finished)
    killThread $ \thread -> do
      reached <- timeout 5000000 (takeMVar entered)
      when (case reached of Nothing -> True; _ -> False) (fail "publication never reached its fresh Finder check")
      killThread thread
      timeout 5000000 (takeMVar finished)
  unless (case settled of Just (Left failure) -> fromException failure == Just ThreadKilled; _ -> False)
    (fail "publication swallowed cancellation or failed to settle")
  afterCancellation <- receipts
  unless (beforeCancellation == afterCancellation) (fail "cancelled publication exposed a receipt")
  let sharedPath = exactPath (fst shared)
  sharedBytes <- BS.readFile sharedPath
  beforeCapturedDrift <- receipts
  BS.writeFile sharedPath (sharedBytes <> BS.singleton 0)
  capturedDrift <- try (publish environment) :: IO (Either IOException ())
  afterCapturedDrift <- receipts
  BS.writeFile sharedPath sharedBytes
  unless (case capturedDrift of Right () -> length afterCapturedDrift == length beforeCapturedDrift + 1; _ -> False)
    (fail "terminal publication depended on a captured original materialization path")
  -- Equal installed bytes at another selected path must still refuse.
  roots <- concat <$> forM (scopeInterfaces retained) (\(iface,path,_) ->
    BS.readFile path >>= either fail (pure . packageInterfaces) . decodeCapturedPackageImports iface)
  root <- case roots of value:_ -> pure value; _ -> fail "publication fixture has no installed package root"
  let owner = mkModule (stringToUnit (packageUnit root)) (mkModuleName (packageModule root))
      alternate = work </> "alternate-package.hi"
  (_,location) <- readPackageInterface environment owner >>= either (fail . show) pure
  copyFile (packagePath root) alternate
  isolatedFinder <- initFinderCache
  addModuleToFinder isolatedFinder (GWIB owner NotBoot) (location {ml_hi_file=alternate})
  beforeSelection <- receipts
  wrongSelection <- try (publish environment {hsc_FC=isolatedFinder}) :: IO (Either IOException ())
  afterSelection <- receipts
  unless (case wrongSelection of
      Left failure -> beforeSelection == afterSelection
        && "package selection or interface bytes differ from the certified import root" `isInfixOf` show failure
      _ -> False)
    (fail "publication accepted an equal-byte alternate package selection")
  check environment originals
  (accepted,refused) <- readIORef verdicts
  putStrLn ("retained publication inputs=" ++ show (Map.size originals) ++ " accepted=" ++ show accepted
    ++ " refused=" ++ show refused ++ "; cancellation and current package selection controls")

-- The model owns values, independently of the implementation's custody map.
-- Every step writes a producer path, then either captures a new original or
-- consumes an earlier one. Mutations and restoration test both snapshot use and
-- the terminal current-path proof; independent requests see the current bytes.
requestInputHistories :: IO ()
requestInputHistories = do
  result <- quickCheckWithResult stdArgs {maxSuccess=80, maxSize=40} $ \steps ->
    let selected = take 40 (steps :: [(NonNegative Int, [Bool])])
        (extended,changed,restored) = historyFlags selected
    in classify (null selected) "empty history"
      $ classify extended "extend retained owner"
      $ classify changed "producer drift"
      $ classify restored "restore captured input"
      $ ioProperty (history selected)
  unless (isSuccess result) (fail "request input custody history property failed")
  continuation <- quickCheckWithResult stdArgs {maxSuccess=100,maxSize=64} $
    \(NonEmpty generated) originDrift aliasDrift ->
      classify originDrift "protected origin drift"
      $ classify aliasDrift "receiving alias drift"
      $ ioProperty (continued (BS.pack [if bit then 1 else 0 | bit <- take 64 (generated :: [Bool])]) originDrift aliasDrift)
  unless (isSuccess continuation) (fail "continued original input history property failed")
  resident <- quickCheckWithResult stdArgs {maxSuccess=80,maxSize=24} $
    \steps -> let edits = [(slot `mod` 5,map (`mod` 4) (take 5 parts)) | (slot,parts) <- steps]
                  keys = concatMap snd edits
              in classify (any (null . snd) edits) "release"
                $ classify (length keys /= length (nub keys)) "equal bodies"
                $ classify (length (nub keys) > 1) "distinct bodies"
                $ ioProperty (residency edits)
  unless (isSuccess resident) (fail "shared input residency disagreed with live path model")
  where
    -- Independently recompute the union of all live paths after each edit.
    -- Compare actual allocations as well as charged and receiving byte counts.
    residency :: [(Int,[Int])] -> IO Bool
    residency edits = withSealedInputBytes (BS.concat values) $ \endpoint -> do
      let reference (path,key) = let body = values !! key
                                in OriginalInputReference path (digest body) (BS.length body) []
                                  (either error id (ownedArenaRange endpoint (size [0..3]) (size [0..key-1])))
          remove old bodies = maybe (fail "lost a live body") pure (releaseInputBodies old bodies)
          change (live,bodies) (slot,parts) = do
            let paths = zipWith (\i key -> ("/owner-" ++ show slot ++ "-" ++ show i,key)) [0::Int ..] parts
            current <- continueWithRetainedBodies bodies emptyCapturedOriginalContent (map reference paths)
            unless (requestInputBytes current == size parts) (fail "body sharing erased a receiving charge")
            let extended = retainInputBodies current bodies
            updated <- case Map.lookup slot live of
              Nothing -> pure extended
              Just (_,old) -> remove old extended
            let kept = if null paths then Map.delete slot live else Map.insert slot (paths,current) live
            allocations <- fmap concat $ forM (Map.elems kept) $ \(owners,custody) ->
              forM owners $ \(path,key) -> do
                held <- capturedRequestInput custody path (digest (values !! key))
                unless (held == values !! key) (fail "wrong body after shared selection")
                pure (key,BSI.toForeignPtr held)
            let keys = nub (map fst allocations)
            unless (length (nub allocations) == length keys && retainedBodyBytes updated == size keys)
              (fail "resident content has duplicate allocations or incorrect physical charge")
            pure (kept,updated)
      (_,settled) <- foldM change (Map.empty,emptyRetainedBodies)
        (edits ++ [(key,[]) | key <- [0..4]])
      pure (retainedBodyBytes settled == 0)
      where
        values = map BS.pack [[1],[2],[1,2],[1,2,3]]
        size = sum . map (toInteger . BS.length . (values !!))
    continued values originDrift aliasDrift = withScratch $ \directory ->
      withSealedInputBytes values $ \endpoint -> do
        let bytes = values
            historical = directory </> "previous-offer"
            oldManifest = directory </> "previous-manifest"
            original = directory </> "protected-origin"
            receiving = directory </> "receiving-alias"
            changed = bytes <> BS.singleton 123
            reference path = OriginalInputReference path (digest bytes) (BS.length bytes) [original]
              (either error id (ownedArenaRange endpoint (toInteger (BS.length bytes)) 0))
        BS.writeFile historical bytes
        BS.writeFile oldManifest (BS.singleton 7)
        BS.writeFile original bytes
        (_,old) <- captureRequestInputs Nothing $ \reader -> do
          _ <- reader oldManifest 1
          reader historical 64
        content <- either fail pure (selectedOriginalContent [reference historical] old)
        removeFile historical
        removeFile oldManifest
        BS.writeFile receiving (if aliasDrift then changed else bytes)
        BS.writeFile original (if originDrift then changed else bytes)
        selected <- continueRequestInputs content [reference receiving]
        actual <- capturedRequestInput selected receiving (digest bytes)
        observed <- revalidateRequestInputs selected
        unless (actual == bytes && requestInputBytes selected == toInteger (BS.length bytes))
          (fail "continuation lost content or inherited historical accounting")
        unless (either (const False) (const True) observed == not (originDrift || aliasDrift))
          (fail "continuation publication disagreed with current selected-path model")
        (_,fresh) <- captureRequestInputs Nothing (\reader -> reader receiving 65)
        freshBytes <- capturedRequestInput fresh receiving (digest (if aliasDrift then changed else bytes))
        unless (freshBytes == if aliasDrift then changed else bytes)
          (fail "fresh acquisition consumed a retained original")
        cold <- try (continueRequestInputs emptyCapturedOriginalContent [reference receiving])
          :: IO (Either IOException RequestOriginalInputs)
        rotatedInput <- either (fail . show) pure cold
        rotatedBytes <- capturedRequestInput rotatedInput receiving (digest bytes)
        rotatedProof <- revalidateRequestInputs rotatedInput
        unless (rotatedBytes == bytes
            && either (const False) (const True) rotatedProof == not (originDrift || aliasDrift))
          (fail "rotation changed owned bytes or ignored the separate current-path proof")
        BS.writeFile receiving bytes
        BS.writeFile original bytes
        revalidateRequestInputs selected >>= either fail pure
        rotated <- continueRequestInputs emptyCapturedOriginalContent [reference receiving]
        revalidateRequestInputs rotated >>= either fail pure
        pure True
    history steps = withScratch $ \directory -> do
      (_,empty) <- captureRequestInputs Nothing (const (pure ()))
      (_,model,owner) <- foldM (step directory) (Map.empty,Map.empty,empty) steps
      observed <- revalidateRequestInputs owner
      let current = fst3Result steps
      -- The final proof is independently determined by the disk model, rather
      -- than by the owner itself or by its readback result.
      pure (either (const False) (const True) observed == (current == model))
    fst3Result = foldl (\current (NonNegative key,bits) -> Map.insert (key `mod` 5) (payload bits) current) Map.empty
    step directory (current,model,owner) (NonNegative key,bits) = do
      let index = key `mod` 5
          path = directory </> show index
          bytes = payload bits
      BS.writeFile path bytes
      (captured,next) <- captureRequestInputs (Just owner) (\reader -> reader path 64)
      let expected = Map.findWithDefault bytes index model
          admitted = Map.insertWith (\_ old -> old) index bytes model
          updated = Map.insert index bytes current
      unless (captured == expected) (fail "scope extension consumed a changed admitted original")
      unless (requestInputBytes next == sum (map (toInteger . BS.length) (Map.elems admitted)))
        (fail "scope extension charged retained input bytes again or lost custody accounting")
      retained <- capturedRequestInput next path (digest expected)
      unless (retained == expected) (fail "captured request input lost its admitted byte identity")
      (_,independent) <- captureRequestInputs Nothing (\reader -> reader path 64)
      fresh <- capturedRequestInput independent path (digest bytes)
      unless (fresh == bytes) (fail "independent request inherited another request's snapshot")
      case mergeRequestInputs next [independent,independent] of
        Left _ | bytes /= expected -> pure ()
        Right transferred | bytes == expected -> do
          removeFile path
          shared <- capturedRequestInput transferred path (digest expected)
          unless (shared == expected && requestInputBytes transferred == requestInputBytes next)
            (fail "duplicate capture transfer reread producer bytes or changed aggregate accounting")
          BS.writeFile path bytes
        _ -> fail "capture transfer disagreed with independent path ownership model"
      pure (updated,admitted,next)
    historyFlags steps =
      let (_,_,extended,changed,restored) =
            foldl observe (Map.empty,Map.empty,False,False,False) steps
      in (extended,changed,restored)
      where
        observe (first,current,extended,changed,restored) (NonNegative key,bits) =
          let index = key `mod` 5
              bytes = payload bits
              original = Map.lookup index first
          in (Map.insertWith (\_ old -> old) index bytes first,Map.insert index bytes current
            ,extended || maybe False (const True) original
            ,changed || maybe False (/= bytes) original
            ,restored || (original == Just bytes && Map.lookup index current /= original))
    payload bits = BS.pack [if bit then 1 else 0 | bit <- take 64 bits]

requestInputBoundaries :: IO ()
requestInputBoundaries = withScratch $ \directory ->
  withSealedInputBytes (BS.pack [1,2,3]) $ \endpoint -> do
    let path = directory </> "original"
        other = directory </> "other"
        bytes = BS.pack [1,2,3]
    BS.writeFile path bytes
    BS.writeFile other bytes
    let reference destination = OriginalInputReference destination (digest bytes) 3 []
          (either error id (ownedArenaRange endpoint 3 0))
    (shared,counts) <- withTiming $ captureDiagnostics
      (continueRequestInputs emptyCapturedOriginalContent [reference path,reference other])
    left <- capturedRequestInput shared path (digest bytes)
    right <- capturedRequestInput shared other (digest bytes)
    unless (BSI.toForeignPtr left == BSI.toForeignPtr right
        && requestInputBytes shared == 6
        && sum (counterValues "original_inputs.content_misses" counts) == 1
        && sum (counterValues "original_inputs.content_hits" counts) == 1)
      (fail "cold continuation duplicated equal content or discarded receiving-path accounting")
    revalidateRequestInputs shared >>= either fail pure
    bracket (BS.readFile other) (BS.writeFile other) $ \_ -> do
      BS.writeFile other (BS.singleton 9)
      held <- capturedRequestInput shared other (digest bytes)
      refused <- revalidateRequestInputs shared
      unless (held == bytes && either (const True) (const False) refused)
        (fail "shared backing storage erased a receiving path's terminal obligation")
    revalidateRequestInputs shared >>= either fail pure
    (escaped,owner) <- captureRequestInputs Nothing $ \reader -> do
      _ <- reader path 3
      pure reader
    BS.writeFile path (BS.singleton 9)
    stable <- capturedRequestInput owner path (digest bytes)
    changed <- revalidateRequestInputs owner
    unless (stable == bytes && either (const True) (const False) changed)
      (fail "producer replacement changed consumption or passed terminal validation")
    BS.writeFile path bytes
    restored <- revalidateRequestInputs owner
    unless (restored == Right ()) (fail "restored producer bytes remained stale in terminal validation")
    afterSeal <- try (escaped path 3) :: IO (Either IOException BS.ByteString)
    unless (either (const True) (const False) afterSeal) (fail "admission reader escaped its lifetime")
    tooSmall <- try (captureRequestInputs (Just owner) (\reader -> reader path 2))
      :: IO (Either IOException (BS.ByteString,RequestOriginalInputs))
    unless (either (const True) (const False) tooSmall) (fail "retained bytes bypassed a stricter bound")
    wrongSeal <- try (capturedRequestInput owner path (replicate 64 '0')) :: IO (Either IOException BS.ByteString)
    missing <- try (capturedRequestInput owner other (digest bytes)) :: IO (Either IOException BS.ByteString)
    unless (all (either (const True) (const False)) [wrongSeal,missing])
      (fail "snapshot lookup reconstructed missing or conflicting authority from disk")
    let copy = directory </> "durable-copy"
    BS.writeFile copy bytes
    aliased <- either fail pure (aliasRequestInputs [(copy,path,digest bytes)] owner)
    (_,aliasedAgain) <- captureRequestInputs (Just aliased) (\reader -> reader copy 3)
    copied <- capturedRequestInput aliasedAgain copy (digest bytes)
    unless (copied == bytes && requestInputBytes aliasedAgain == requestInputBytes owner)
      (fail "durable original alias retained or charged another payload")
    unless (case aliasRequestInputs [(copy,path,replicate 64 '0')] owner of Left _ -> True; _ -> False)
      (fail "durable original alias accepted a conflicting seal")
    (_,independentCopy) <- captureRequestInputs Nothing (\reader -> reader copy 3)
    transferredAlias <- either fail pure (mergeRequestInputs aliased [aliasedAgain,independentCopy])
    unless (requestInputBytes transferredAlias == requestInputBytes owner)
      (fail "alias transfer charged a captured copy twice")
    removeFile copy
    missingAlias <- revalidateRequestInputs transferredAlias
    unless (either (const True) (const False) missingAlias)
      (fail "terminal publication ignored a missing durable support alias")
    stableAlias <- capturedRequestInput transferredAlias copy (digest bytes)
    unless (stableAlias == bytes) (fail "deleted durable alias changed captured consumption")
    BS.writeFile copy bytes
    revalidateRequestInputs transferredAlias >>= either fail pure
    removeFile path
    removeFile copy
    let purpose = directory </> "protected-purpose-interface"
    relocated <- either fail pure (aliasRequestInputs [(purpose,path,digest bytes)] owner)
    (body,continued) <- withCapturedRequestInputTokens relocated (\reader -> reader purpose 3)
    originalBody <- capturedRequestInputToken owner path (digest bytes)
    unless (BSI.toForeignPtr (artifactBytes body) == BSI.toForeignPtr (artifactBytes originalBody)
        && requestInputBytes continued == requestInputBytes owner)
      (fail "new purpose path reopened a deleted source or copied its captured payload")
    BS.writeFile other (BS.singleton 9)
    (_,conflicting) <- captureRequestInputs (Just owner) (\reader -> reader other 3)
    unless (case aliasRequestInputs [(other,path,digest bytes)] conflicting of Left _ -> True; _ -> False)
      (fail "purpose alias replaced another captured path")
    BS.writeFile path bytes
    BS.writeFile copy bytes
    BS.writeFile other bytes
    let config = "TIDEPOOL_REQUEST_CAPTURE_BYTES"
        restore Nothing = unsetEnv config
        restore (Just value) = setEnv config value
    bracket (lookupEnv config) restore $ \_ -> do
      setEnv config "5"
      (_,bounded) <- captureRequestInputs Nothing (\reader -> reader path 3)
      exceeds <- try (captureRequestInputs (Just bounded) (\reader -> reader other 3))
        :: IO (Either IOException (BS.ByteString,RequestOriginalInputs))
      unless (either (const True) (const False) exceeds) (fail "aggregate capture budget was applied per file")
      unless (requestInputBytes bounded == 3) (fail "encoded input accounting differs from retained bytes")
      unless (case retainRequestEncodedBytes [captureArtifactBytes bytes] bounded of Nothing -> True; _ -> False)
        (fail "new encoded graph bytes bypassed the request aggregate budget")
      let graphBytes = BS.pack [4,5]
      graphOwner <- maybe (fail "bounded encoded graph was refused") pure
        (retainRequestEncodedBytes [captureArtifactBytes graphBytes] bounded)
      unless (requestInputBytes graphOwner == 5
          && fmap requestInputBytes (retainRequestEncodedBytes [captureArtifactBytes graphBytes] graphOwner) == Just 5)
        (fail "encoded graph generations lost accounting or charged the same graph again")
      -- A donor allowance cannot enlarge the receiver. Transfer shares bytes,
      -- including duplicate donors, and observes no current producer path.
      setEnv config "64"
      (_,donor) <- captureRequestInputs Nothing (\reader -> reader other 3)
      setEnv config "5"
      content <- either fail pure (selectedOriginalContent [reference other] donor)
      continued <- continueRequestInputs content [reference path]
      unless (requestInputBytes continued == 3) (fail "continued bytes inherited the donor allowance")
      continuationOverflow <- try (continueRequestInputs content [reference path,reference copy])
        :: IO (Either IOException RequestOriginalInputs)
      unless (either (const True) (const False) continuationOverflow)
        (fail "content hits bypassed the fresh receiving aggregate budget")
      (_,receiving) <- captureRequestInputs Nothing (const (pure ()))
      removeFile other
      transferred <- either fail pure (mergeRequestInputs receiving [donor,donor])
      transferredBytes <- capturedRequestInput transferred other (digest bytes)
      unless (transferredBytes == bytes && requestInputBytes transferred == 3)
        (fail "capture transfer reread deleted producer bytes or charged a duplicate owner")
      unless (case mergeRequestInputs bounded [donor] of Left _ -> True; _ -> False)
        (fail "capture transfer inherited donor allowance instead of receiving budget")
      BS.writeFile other (BS.singleton 7)
      (_,conflicting) <- captureRequestInputs Nothing (\reader -> reader other 3)
      unless (case mergeRequestInputs transferred [conflicting] of Left _ -> True; _ -> False)
        (fail "capture transfer replaced an admitted path with conflicting owner bytes")
      BS.writeFile other bytes
      setEnv config "0"
      invalid <- try (captureRequestInputs Nothing (const (pure ())))
        :: IO (Either IOException ((),RequestOriginalInputs))
      unless (either (const True) (const False) invalid) (fail "invalid capture budget silently selected a default")
    cancelled <- try (captureRequestInputs Nothing (\_ -> throwIO ThreadKilled))
      :: IO (Either AsyncException ((),RequestOriginalInputs))
    unless (case cancelled of Left ThreadKilled -> True; _ -> False)
      (fail "capture admission converted asynchronous cancellation")

worldRowBudgetChecks :: IO ()
worldRowBudgetChecks = withScratch $ \work -> do
  let row bytes = prepareModuleProductEncoding ("main","Fixture",bytes,[])
      -- Share an actual framed module shape. The aggregate test represents
      -- four GiB of logical expansion with a single MiB of interface bytes.
      legal = row (BS.replicate (1024 * 1024) 42)
      logicalLimit = 4 * 1024 * 1024 * 1024
      within = fromInteger (logicalLimit `div` moduleProductSize legal)
      unvisited = error "World row budget traversed past the offending row"
      issue offer rows = writeWorldRowInventory False work offer rows >> pure ()
      refuse offer reason rows = do
        result <- try (issue offer rows) :: IO (Either IOException ())
        case result of
          Left err | reason `isInfixOf` show err -> pure ()
          _ -> fail ("expected World row refusal at " ++ reason)
  issue Set.empty [legal]
  before <- mapM (BS.readFile . (work </>)) ["module-product-manifest.cbor","module-product-pack.cbor"]
  validateWorldRowSizes (replicate within legal)
  refuse Set.empty "World module expanded singleton bytes " (replicate (within + 1) legal ++ [unvisited])
  refuse Set.empty "World module singleton bytes " [row (BS.replicate (64 * 1024 * 1024) 7),unvisited]
  let mib = 1024 * 1024
      framing = BS.length (moduleProductBytes legal) - mib
      packed = row (BS.replicate (mib - framing) 42)
      body = moduleProductBytes packed
  unless (BS.length body == mib) (fail "boundary fixture did not issue its exact one-MiB singleton")
  validateWorldRowSizes (replicate 4095 packed)
  forM_ [Set.empty,Set.singleton (SHA.hash body,fromIntegral mib)] $ \offer ->
    refuse offer "World module manifest and complete pack bytes " (replicate 4096 packed ++ [unvisited])
  after <- mapM (BS.readFile . (work </>)) ["module-product-manifest.cbor","module-product-pack.cbor"]
  unless (before == after) (fail "rejected row budget replaced a previously issued manifest or pack")

freshOutputSealSetLaws :: IO ()
freshOutputSealSetLaws = withScratch $ \work -> do
  let firstPath = work </> "first-output.bin"
      secondPath = work </> "second-output.bin"
      firstBytes = BS.pack [1,2,3]
      secondBytes = BS.pack [4,5,6]
      conflictingBytes = BS.pack [9,8,7]
      seal writes = freshOutputSealsFromWrites writes []
      merged seals = foldM appendFreshOutputSeals emptyFreshOutputSeals seals
  first <- either fail pure (seal [(firstPath,firstBytes)])
  let stream = BL.fromChunks (map BS.singleton (BS.unpack firstBytes))
  (streamed,rawDigest) <- writeFreshOutputStream firstPath 3 stream
  written <- BS.readFile firstPath
  unless (written == firstBytes && SHA.hash written == rawDigest
      && freshOutputSealFacts streamed == freshOutputSealFacts first)
    (fail "physical chunks changed the actual file or its seal")
  forM_ [(2,"exceeded its measured framing"),(4,"differed from its measured framing")] $ \(bound,reason) -> do
    outcome <- try (writeFreshOutputStream secondPath bound stream) :: IO (Either IOException (FreshOutputSeals,BS.ByteString))
    case outcome of
      Left err | reason `isInfixOf` show err -> pure ()
      _ -> fail "physical stream issued a seal for mismatched framing"
  second <- either fail pure (seal [(secondPath,secondBytes)])
  duplicateFirst <- either fail pure (seal [(firstPath,firstBytes),(firstPath,firstBytes)])
  conflict <- either fail pure (seal [(firstPath,conflictingBytes)])
  let captured = [(firstPath,writtenArtifact (captureArtifactBytes firstBytes))]
  let offeredBody = captureArtifactBytes firstBytes
      pin = (artifactDigestBytes offeredBody,fromIntegral (BS.length firstBytes))
  held <- deliverArtifact (Set.singleton pin) offeredBody (fail "offered output wrote bytes")
  refused <- deliverArtifact (Set.singleton (fst pin,snd pin + 1)) offeredBody (pure ())
  unless (deliveredByHost held && not (deliveredByHost refused))
    (fail "file offer did not require both the digest and length")
  sparse <- either fail pure (freshOutputSealsFromWrites [] [(firstPath,held)])
  case appendFreshOutputSeals first sparse of
    Left _ -> pure ()
    Right _ -> fail "physical and receiver-held outputs claimed the same path"
  mixed <- either fail pure (freshOutputSealsFromWrites [(firstPath,firstBytes)] captured)
  unless (freshOutputSealFacts mixed == freshOutputSealFacts first)
    (fail "raw and captured writes issued different identities for identical bytes")
  case freshOutputSealsFromWrites [(firstPath,conflictingBytes)] captured of
    Left reason | reason == "fresh output writer issued conflicting bytes for one path" -> pure ()
    _ -> fail "conflicting raw and captured writes must refuse the same path"
  forM_ (permutations [(firstPath,firstBytes),(secondPath,secondBytes),(firstPath,firstBytes)]) $ \ordered ->
    case seal ordered of
      Left reason -> fail ("same-content output grouping depended on input order: " ++ reason)
      Right _ -> pure ()
  forM_ (permutations [first,duplicateFirst,second]) $ \ordered -> do
    joined <- either fail pure (merged ordered)
    case appendFreshOutputSeals joined conflict of
      Left _ -> pure ()
      Right _ -> fail "merged output set lost same-path conflict detection"
  case seal [(firstPath,firstBytes),(firstPath,conflictingBytes)] of
    Left _ -> pure ()
    Right _ -> fail "seal factory accepted conflicting writes to one path"
  case appendFreshOutputSeals first conflict of
    Left _ -> pure ()
    Right _ -> fail "seal union accepted conflicting content for one path"
  _ <- either fail pure (appendFreshOutputSeals emptyFreshOutputSeals first)
  _ <- either fail pure (appendFreshOutputSeals second emptyFreshOutputSeals)
  -- TYPE custody and output ownership have distinct identities: moving an
  -- unchanged type interface preserves its issued descriptor, while an output
  -- path still refuses a changed body above. Neither comparison grants native
  -- implementation authority.
  let body = captureArtifactBytes firstBytes
      artifact = ExactIfaceArtifact "main" "CapturedType" firstPath (artifactSha256 body)
        [("main","RequiredType")]
      previous = Map.singleton ("main","CapturedType") (artifact,body)
      relocated = artifact {exactPath=secondPath}
      additions value = Map.singleton ("main","CapturedType") value
      requireConflict value = case retainTypeInterfaceCaptures previous (additions value) of
        Left _ -> pure ()
        Right _ -> fail "retained TYPE custody accepted a changed owner, body, seal or requirement"
  kept <- either fail pure (retainTypeInterfaceCaptures previous (additions (relocated,body)))
  unless (kept == previous) (fail "TYPE relocation replaced the already-issued descriptor")
  let different = captureArtifactBytes conflictingBytes
  requireConflict (relocated {exactSha256=artifactSha256 different},different)
  requireConflict (relocated {exactSha256=artifactSha256 different},body)
  requireConflict (relocated {exactRequirements=[]},body)
  requireConflict (relocated {exactModule="ForeignType"},body)
  fresh <- either fail pure (retainTypeInterfaceCaptures Map.empty (additions (artifact,body)))
  unless (fresh == previous) (fail "fresh TYPE custody lost its actual issued capture")

-- Fixture requests pass the production pure admission before compiler binding.
admitFixtureRequest :: WorkerRequest -> AdmittedWorkerRequest
admitFixtureRequest request = either (error . show) id (admitWorkerRequest request)

-- Genuine native certificates enter through the file issuer first. The arena
-- adapter changes transport only; Rust issuer/lease coverage is a separate test.
candidateNativeCensusTransport :: IO ()
candidateNativeCensusTransport = withTiming $ withScratch $ \work -> do
  forM_ ["OptionalWarmer.hs","OptionalAnchor.hs","OptionalSupport.hs"] $ \name ->
    copyFile ("test-source-boot/fixtures" </> name) (work </> name)
  original <- runPipelineSessionSelected (PreparedProducts Nothing) Set.empty CertifyHomeProductsCompile
    Nothing (work </> "OptionalWarmer.hs") [work] Nothing
  fixture <- capturePreparedFixture work original
  writeGenuineCandidateManifestFor ["OptionalAnchor","OptionalSupport"] work fixture
  let path = work </> "module-candidates.cbor"
      text = TString . T.pack
      encode = toStrictByteString . encodeTerm
      replace index value fields = take index fields ++ value : drop (index+1) fields
      requireRefusal label expected action = action >>= \result -> case result of
        Left reason | expected `isInfixOf` reason -> pure ()
                    | otherwise -> fail (label ++ " refused at another boundary: " ++ reason)
        Right _ -> fail (label ++ " was accepted")
      censusFacts reader candidate = do
        let census = candidateNativeCensus candidate
        native <- readOriginalNativeCensusWith (\input bound -> artifactBytes <$> reader input bound)
          (candidateNativeCensusPath census) (candidateNativeCensusSha256 census)
        unless (nativeCensusOwner native ==
            (candidateUnit candidate,candidateModule candidate,candidateModuleVersion candidate,
             candidateInterfaceSha256 candidate,candidateProductSha256 candidate)
          && nativeCensusCanonicalCertificate native ==
            Just (candidateCertificateSha256 (candidateModuleInterface candidate)))
          (fail "genuine candidate census changed its issuing native/canonical owner")
        pure native
      readManifest value = BS.writeFile path (encode value) >> readModuleCandidates path
  fresh <- readModuleCandidates path >>= either fail pure
  unless (length fresh == 2 && all ((== Nothing) . candidateInputCustody) fresh)
    (fail "native census transport needs two genuinely issued file candidates")
  (freshFacts,freshCapture) <- captureRequestInputTokens Nothing $ \reader -> mapM (censusFacts reader) fresh
  envelope <- readCodecTerm path
  fields <- case envelope of
    TList values@[TString "TPMCAN",TString "12",_,_,TList _,_,_,TList [TString "fresh-files"]] -> pure values
    _ -> fail "genuine candidate census fixture has another paired layout"
  rows <- case fields !! 4 of TList values -> pure values; _ -> fail "candidate rows absent"
  let changeFirst change = case rows of
        TList row:rest -> TList (replace 4 (TList (TList (change row):rest)) fields)
        _ -> error "genuine candidate row absent"
  requireRefusal "previous layout" "unsupported" (readManifest (TList (replace 1 (TString "11") (replace 4
    (TList [TList (take 16 row) | TList row <- rows]) fields))))
  requireRefusal "missing descriptor" "seventeen fields" (readManifest (changeFirst (take 16)))
  requireRefusal "wrong descriptor role" "native census evidence" (readManifest
    (changeFirst (replace 16 (TList [TString "module",TString "/wrong-role",text (replicate 64 'a')]))))
  forM_ [("relative census path","relative.census",replicate 64 'a')
        ,("noncanonical census seal","/absolute.census",replicate 64 'A')] $ \(label,input,sha) ->
    requireRefusal label "invalid candidate native census descriptor" (readManifest
      (changeFirst (replace 16 (TList [TString "native-census",text input,text sha]))))
  let first = head fresh
      descriptor = candidateNativeCensus first
      censusPath = candidateNativeCensusPath descriptor
      censusSha = candidateNativeCensusSha256 descriptor
  censusBytes <- BS.readFile censusPath
  BS.writeFile censusPath (BS.cons (BS.head censusBytes `xor` 1) (BS.tail censusBytes))
  badBody <- try (readOriginalNativeCensusWith (\input _ -> BS.readFile input) censusPath censusSha)
    :: IO (Either IOException OriginalNativeCensus)
  unless (either (const True) (const False) badBody) (fail "native census reader accepted changed bytes")
  BS.writeFile censusPath censusBytes
  graphParts <- case fields !! 5 of
    TList [TList descriptors,TList references] -> do
      let paths = Map.fromList [(sha,T.unpack input) | TList [TString sha,TString input] <- descriptors]
      pure (Map.fromListWith (++) [((T.unpack unit,T.unpack name),[(InputGraph,paths Map.! sha,T.unpack sha)])
        | TList [TString unit,TString name,_,_,_,TString sha] <- references])
    _ -> fail "genuine candidate graph parcel absent"
  let candidateParts candidate =
        let proof = candidateModuleInterface candidate
            (core,coreSha) = candidateCoreDescriptor proof
            census = candidateNativeCensus candidate
        in [(InputInterface,candidateInterface candidate,candidateInterfaceSha256 candidate)
          ,(InputPackages,candidatePackageImports candidate,candidatePackageImportsSha256 candidate)
          ,(InputCertificate,candidateCertificatePath proof,candidateCertificateSha256 proof)
          ,(InputCore,core,coreSha),(InputNative,candidateProductPath candidate,candidateProductSha256 candidate)
          ,(InputCensus,candidateNativeCensusPath census,candidateNativeCensusSha256 census)]
      owners = [((candidateUnit candidate,candidateModule candidate),candidateParts candidate ++
          Map.findWithDefault [] (candidateUnit candidate,candidateModule candidate) graphParts) | candidate <- fresh]
      parts = Set.toAscList (Set.fromList (concatMap snd owners))
      producer = candidateProducerSha256 first
  bodies <- forM parts $ \(_,input,sha) -> do
    bytes <- BS.readFile input
    unless (digest bytes == sha) (fail "genuine candidate part changed before arena capture")
    pure (input,bytes)
  let byPath = Map.fromList bodies
      (extent,ranges) = foldl (\(offset,values) (input,bytes) ->
        (offset + BS.length bytes,Map.insert input (offset,BS.length bytes) values))
        (0,Map.empty) (Map.toAscList byPath)
      backing = BS.concat (Map.elems byPath)
  withSealedInputBytes backing $ \endpoint -> do
    selected <- forM owners $ \(key,ownerParts) -> do
      references <- forM ownerParts $ \(kind,input,sha) -> do
        let (offset,size) = ranges Map.! input
        range <- either fail pure (ownedArenaRange endpoint (toInteger extent) (toInteger offset))
        pure (kind,OriginalInputReference input sha size [] range)
      pure (key,references)
    let image (key@(unit,name),references) =
          let ordered = sortOn (\(kind,reference) -> (kind,originalInputSha256 reference)) references
              part (kind,reference) =
                let (offset,_) = ranges Map.! originalInputPath reference
                in TList [text (inputKindTag kind),text (originalInputPath reference),text (originalInputSha256 reference)
                  ,TInt (originalInputLength reference),TList [],TList [TInt 0,TInt offset]]
          in TList [text producer,text unit,text name,text (inputImageDigest producer key ordered),TList (map part ordered)]
        acquisition inputEndpoint images = TList [TString "continue-originals",TList [TList [text inputEndpoint,TInt extent]],TList (map image images)]
        continuedAt inputEndpoint images = TList (replace 7 (acquisition inputEndpoint images) fields)
        continued = continuedAt endpoint
        roleRefusal label changed = requireRefusal label "receiving owners and roles" (readManifest (continued changed))
    let oversized = case acquisition endpoint selected of
          TList [tag,arenas,TList images] -> TList [tag,arenas,TList (map enlargeImage images)]
          _ -> error "owned candidate acquisition absent"
        enlargeImage (TList [p,u,n,sha,TList imageParts]) = TList [p,u,n,sha,TList (map enlargePart imageParts)]
        enlargeImage _ = error "owned candidate image absent"
        enlargePart (TList [TString "census",input,sha,_,origins,location]) =
          TList [TString "census",input,sha,TInt (32*1024*1024+1),origins,location]
        enlargePart part = part
    requireRefusal "census declared byte bound" "artifact bound"
      (readManifest (TList (replace 7 oversized fields)))
    roleRefusal "missing census role" [(key,filter ((/= InputCensus) . fst) references) | (key,references) <- selected]
    let censusParts = [(kind,reference) | (_,references) <- selected,(kind,reference) <- references,kind == InputCensus]
    case (selected,censusParts) of
      ([(keyA,partsA),(keyB,partsB)],[censusA,censusB]) -> roleRefusal "cross-owner census transport"
        [(keyA,censusB : filter ((/=InputCensus) . fst) partsA),(keyB,censusA : filter ((/=InputCensus) . fst) partsB)]
      _ -> fail "cross-owner control needs two distinct genuine census owners"
    roleRefusal "wrong census transport role" [(key,[(if kind == InputCensus then InputNative else kind,reference)
      | (kind,reference) <- references]) | (key,references) <- selected]
    let (censusOffset,_) = ranges Map.! censusPath
        alteredBacking = BS.take censusOffset backing <>
          BS.cons (BS.index backing censusOffset `xor` 1) (BS.drop (censusOffset+1) backing)
    withSealedInputBytes alteredBacking $ \changedEndpoint ->
      requireRefusal "changed continued census bytes" "admitted bytes"
        (readManifest (continuedAt changedEndpoint selected))
    offered <- readManifest (continued selected) >>= either fail pure
    continuedFacts <- forM offered $ \candidate -> case candidateInputCustody candidate of
      Just custody -> fst <$> withCapturedRequestInputTokens custody (\reader -> censusFacts reader candidate)
      Nothing -> fail "continued candidate lost captured input custody"
    unless (continuedFacts == freshFacts) (fail "continued native census differs from file capture")
    forM_ (Map.keys byPath) removeFile
    (freshAfterRemoval,freshAgain) <- withCapturedRequestInputTokens freshCapture $ \reader -> mapM (censusFacts reader) fresh
    unless (freshAfterRemoval == freshFacts && requestInputBytes freshAgain == requestInputBytes freshCapture)
      (fail "fresh captured census changed after scratch removal")
    afterRemoval <- readModuleCandidates path >>= either fail pure
    forM_ (zip afterRemoval freshFacts) $ \(candidate,expected) -> case candidateInputCustody candidate of
      Just custody -> do
        (actual,_) <- withCapturedRequestInputTokens custody (\reader -> censusFacts reader candidate)
        unless (actual == expected) (fail "continued census changed after scratch removal")
      Nothing -> fail "continued census reacquired deleted files"
    unless (map candidateOriginalIdentity offered == map candidateOriginalIdentity afterRemoval)
      (fail "continued census transport changed the offered native identities")
  putStrLn "candidate native census transport: genuine file capture, sealed-arena reader, descriptor/role/seal refusals and scratch removal passed; native admission remains separate"

-- These exact receipt bytes also feed the host's product context tests.
worldProductIdentityVectors :: IO ()
worldProductIdentityVectors = do
  let executable = WorldExecutableStage (concat (replicate 32 "ab"))
      declaration = WorldDeclarationStage 7 "main" "Fixture.Declaration"
      prologue = WorldPrologueStage 7 "main" "Fixture.Declaration"
      encoded = toStrictByteString . encodeWorldCellStageIdentity
      vectors =
        [(executable,"8264657865637840" ++ concat (replicate 32 "6162"))
        ,(declaration,"846b6465636c61726174696f6e07646d61696e73466978747572652e4465636c61726174696f6e")
        ,(prologue,"846870726f6c6f67756507646d61696e73466978747572652e4465636c61726174696f6e")]
  forM_ vectors $ \(identity,expectedHex) -> do
    expected <- rawWorldHex expectedHex
    unless (encoded identity == expected)
      (fail ("World stage identity differs from its receipt vector: " ++ show identity))
  let variants = [declaration,prologue,executable
        ,WorldDeclarationStage 8 "main" "Fixture.Declaration"
        ,WorldDeclarationStage 7 "other-unit" "Fixture.Declaration"
        ,WorldDeclarationStage 7 "main" "Fixture.Other"
        ,WorldExecutableStage (concat (replicate 32 "af"))]
  unless (Set.size (Set.fromList (map encoded variants)) == length variants)
    (fail "World stage receipt erased an identity coordinate")

-- Independent Rust/Python canonical-CBOR vectors; no production receipt issuer.
worldOperandIdentityVectors :: IO ()
worldOperandIdentityVectors = do
  let symbol = SymbolIdentity "main" "Tidepool.Session.Val.G7" "value" "supplied" Nothing
      cid = BS.pack [1,113,18,32] <> BS.replicate 32 4
      reference = (symbol,77,19,7,cid)
      digest exposure = worldCellOperandIdentity exposure reference
  expectedInput <- rawWorldHex "254fffd3a70a49dd95f1eac0c0d3c6263c44bc2c943319978d62909d101884b9"
  expectedSession <- rawWorldHex "338e94ccf269d39d4637a80abc442047825f2a7ac3016abcf92a3f1fad8fe501"
  unless (digest WorldInputOperand == expectedInput && digest WorldSessionInputOperand == expectedSession)
    (fail "operand semantic identity differs from independent canonical-CBOR vectors")
  let changedSymbols =
        [ symbol {symbolUnit="other"}, symbol {symbolModule="Other"}
        , symbol {symbolNamespace="type"}, symbol {symbolOccurrence="other"}
        , symbol {symbolRecordParent=Just "Record"} ]
      changedReferences = [(changed,77,19,7,cid) | changed <- changedSymbols]
        ++ [(symbol,78,19,7,cid),(symbol,77,20,7,cid),(symbol,77,19,8,cid)
           ,(symbol,77,19,7,BS.pack [1,113,18,32] <> BS.replicate 32 5)]
  forM_ changedReferences $ \changed ->
    unless (worldCellOperandIdentity WorldInputOperand changed /= digest WorldInputOperand)
      (fail "operand identity omitted a selected reference coordinate")
