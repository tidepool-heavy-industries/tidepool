{-# LANGUAGE LambdaCase #-}
{-# LANGUAGE OverloadedStrings #-}

module CellSplitterCases where

import Control.Monad (forM, forM_, unless, void, when)
import Control.Concurrent (forkIO, newEmptyMVar, putMVar, takeMVar)
import Control.Exception (AsyncException(ThreadKilled), SomeException, bracket, bracket_, displayException, evaluate, finally, fromException, throwIO, try)
import qualified Data.Map.Strict as Map
import qualified Data.Set as Set
import Control.Monad.IO.Class (liftIO)
import Data.IORef (newIORef, modifyIORef', readIORef, writeIORef)
import Data.List (intercalate, isInfixOf, isPrefixOf, isSuffixOf, sort, stripPrefix, tails)
import Data.Char (digitToInt, isDigit)
import Data.Data (Data, Typeable, cast, gmapQ)
import Data.Dynamic (fromDynamic)
import qualified Data.ByteString as BS
import qualified Data.ByteString.Lazy as BSL
import qualified Data.Text as Text
import qualified Data.Text.Encoding as TE
import Codec.CBOR.Encoding (encodeListLen, encodeString)
import Codec.CBOR.Read (deserialiseFromBytes)
import Codec.CBOR.Term (Term(..), decodeTerm)
import Codec.CBOR.Write (toStrictByteString)
import GHC hiding (Target)
import GHC.Types.Name.Reader (rdrNameOcc, mkRdrUnqual, greRdrNames, greName, globalRdrEnvElts)
import GHC.Builtin.Types (intTy, intDataCon)
import GHC.Builtin.Names (genClassKey)
import GHC.Core.Class (className)
import GHC.Core.InstEnv (is_cls, is_tys)
import GHC.Core.TyCon (tyConName)
import GHC.Core qualified as Core
import GHC.Core.DataCon (dataConWorkId, dataConRepArgTys, dataConTheta)
import GHC.Core.Coercion (mkPrimEqPred)
import GHC.Core.Type (mkInvisFunTys, isPredTy, splitTyConApp_maybe)
import GHC.Core.Predicate (isCoVarType)
import GHC.Core.TyCo.Rep (Scaled(..))
import GHC.Core.TyCo.Compare (eqType)
import GHC.Unit.Module.ModGuts (CgGuts, cg_binds)
import GHC.Unit.Module (Module, moduleNameSlashes, moduleUnit)
import GHC.Unit.Types (stringToUnit, unitString)
import GHC.Stg.Syntax (CgStgTopBinding)
import GHC.Stg.Syntax qualified as Stg
import GHC.Types.Literal (Literal(..), LitNumType(..))
import GHC.Types.Var.Set (IdSet)
import GHC.Types.Var (isId, isCoVar, varType, varName)
import System.Mem.StableName (StableName, makeStableName)
import GHC.Types.Name.Occurrence (mkVarOcc, mkRecFieldOcc, occNameString, fieldOcc_maybe)
import GHC.Types.Name (nameModule_maybe, nameOccName, getOccString, nameUnique)
import GHC.Tc.Types (TcGblEnv, tcg_rn_decls, tcg_mod, tcg_type_env, tcg_insts, tcg_rdr_env)
import GHC.Types.TypeEnv (typeEnvIds)
import GHC.Tc.Utils.TcType (tcSplitSigmaTy)
import GHC.Types.SourceText (il_value, sl_fs)
import GHC.Types.PkgQual (RawPkgQual(..))
import GHC.Types.Fixity (Fixity(..))
import GHC.LanguageExtensions (Extension(ImportQualifiedPost))
import GHC.Driver.Session (xopt, xopt_set, xopt_unset, parseDynamicFilePragma, gopt_set, PackageDBFlag(..), PkgDbRef(..))
import GHC.Driver.Backend (interpreterBackend)
import GHC.Driver.Env (HscEnv, hsc_HPT)
import GHC.Unit.Home.ModInfo (lookupHpt, hm_iface)
import GHC.Unit.Module.ModIface (mi_module, mi_iface_hash, mi_mod_hash, mi_usages)
import GHC.Unit.Module.Deps (Usage(..))
import GHC.Utils.Fingerprint (fingerprintByteString)
import GHC.Parser.Header (getOptions)
import GHC.Driver.Config.Parser (initParserOpts)
import GHC.Data.StringBuffer (stringToStringBuffer)
import qualified GHC.Parser as Parser
import GHC.Parser.Lexer (ParseResult(..), initParserState, unP)
import GHC.Data.FastString (mkFastString, unpackFS)
import GHC.Types.SrcLoc (mkRealSrcLoc)
import GHC.Types.SourceError (SourceError)
import Tidepool.Binders
import Tidepool.TurnSource
  ( extractModuleName, spliceTemplate, generatedScaffoldModuleName, renameScaffoldModuleHeader
  , captureCompilerDefaultRecipe, qualifyCompilerDefault, preambleDefaultDeclaration, preambleImportMarker, preambleDefaultMarker
  , ImportOrigin(..), importRenderingSource, importRenderingOrigins, literalImportRendering )
import Test.QuickCheck qualified as QC
import Tidepool.SessionArtifacts (mkBoundBinders)
import Tidepool.DiagJson (Diag (..), DiagSeverity(..), DependencyLoadFailure(..), diagsFromSourceError)
import Tidepool.ExtractUtil (getLibdir, shaHex)
import Tidepool.WorkerDiagnostics (throwCellSplitError, sourceFailureDiagnostics)
import Tidepool.Test.Runner (requiredInput)
import Tidepool.ExecutionSchema (SymbolIdentity(..))
import Tidepool.ExactScope (readExactScope)
import Tidepool.CompilerProducts (newPreparedOriginalInterfaceArtifacts)
import Tidepool.ExactHydration
  ( OriginalInterfaceArtifacts, newOriginalInterfaceArtifacts, newOriginalInterfaceArtifactsWithSessionCaptures
  , originalInterfaceBytes, originalInterfaceSha256, CheckedTemplateImports(..)
  , captureProtectedTemplateImportsAt, renderProtectedTemplateImports
  , generatedCheckingTemplateRecipe, generatedCheckingTemplateRecipeWithImportRendering, captureGeneratedScaffoldSource
  , parseCapturedGeneratedImports, capturedGeneratedImportSyntax
  , capturedGeneratedImportOccurrences, capturedGeneratedImportOccurrenceOrigin )
import Tidepool.ImportSyntax (capturedParsedSource)
import Tidepool.FinalizedModuleArtifacts
  ( FinalizedModuleArtifacts, captureFinalizedModuleArtifacts, materializeFinalizedModuleArtifacts, finalizedLocalAdmissions, localFinalizedRequirements, finalizedInterfaceSeals, finalizedValueInterfaceSeals, encodeFinalizedModuleArtifacts )
import GHC.Utils.Outputable (ppr, showSDocUnsafe)
import Tidepool.CheckedPrefixImports (ProgramDeclarationImports(..), refineProgramDeclarationImports, refineParsedDeclarationImports, selectedImportNames)
import Tidepool.DeclarationJoin (interfaceExports, DeclarationExport(..))
import Tidepool.ImportSyntax
  ( captureImportSyntax, matchDriverImports, beginImportRefinement
  , refinedImportOccurrences, importOccurrenceId, importOccurrenceDescriptor, importOccurrenceLineage, ImportLineage(..) )
import Tidepool.CheckedCell (NativeParsedModule, nativeParsedModule, nativeImportSyntax, unannotatedModule, typecheckNativeModule)
import Tidepool.TypedSegment.Source
  ( ParsedModuleDemand, prepareModuleDemand, projectRefinedDemandImports, moduleInputOccurrences
  , moduleImportRequests, newSegmentDemandScope )
import Tidepool.TypedSegment.Types (TypedSegmentFailure(..), TypedItemPlacement(..))
import Tidepool.GhcPipeline
import Tidepool.ExtractRequest
  ( ExactInputsRequest(..), ExactInputsAcquisition(..), EnsureExactInputsOutcome(..), ExactInputsRejection(..)
  , WorldResidency(..), WorldNonRetentionReason(..), WorldAcquisitionMiss(..), encodeEnsureExactInputsOutcomeWithin
  , WorldQueryRequest(..), WorldQueryQuestion(..), WorldPublicQuestion(..), WorldObservationQuery(..)
  , WorldCellRecipe(..), WorldCellOperandRequest(..), WorldCellSyntax(..), WorldCellPlanRequest(..), WorldCellPrepareRequest(..), PlannedCellSlot(..)
  , StructuredInspection(..), InspectionProvenance(..)
  , InspectionRequest(..), RequestField(..), RequestShapeError(..), RequestOperation(..), WorkerRequest(..)
  , ExactNameInspection(..), StructuredNameScope(..), StructuredNameNamespace(..)
  , RequestOptions(..), admittedRequestOptions
  , admitWorkerRequest, requestOperation, validateRequestShape, workerArgv, workerRequestFromArgv, workerRequestFromBytes )
import Tidepool.Introspection (InfoEntry(..), InspectionResult(..), runInspection)
import Tidepool.DependencyEvidence
import Tidepool.Session
  ( Generation(..), SessionModule(..), SessionModuleKind(..), SessionScope(..)
  , mkThinSessionIface, writeSessionIface, injectSessionIface, renderSessionModule
  , sessionHiPath, capturedSessionInterface, injectSessionScopeWithCaptures )
import Tidepool.PreparedStg (pmModule, pmBindings)
import Tidepool.Timing
  ( InterfaceStage(..), InterfaceReuse(..), measureModuleInterface )
import System.Directory
  ( getTemporaryDirectory, createDirectory, createDirectoryIfMissing
  , removeFile, removeDirectoryRecursive, copyFile
  , getPermissions, setPermissions, setOwnerExecutable, listDirectory )
import System.FilePath ((</>), takeDirectory, takeExtension)
import System.IO (openTempFile, hClose, hFlush, readFile', stderr)
import GHC.IO.Handle (hDuplicate, hDuplicateTo)
import System.Environment (lookupEnv, setEnv, unsetEnv)

requestValidationChecks :: IO ()
requestValidationChecks = do
  certificationRequestValidation
  checkingSourceRequestRoundTrip
  portableOutputRequestValidation
  requestShapeValidation
  requestOperationAdmission
  requestFieldOrdering
  putStrLn "request validation: 6 groups passed (certification, source-check round-trip, portable output, mode shapes, operation admission, field ordering)"

generatedScaffoldIdentityChecks :: IO ()
generatedScaffoldIdentityChecks = do
  libdir <- getLibdir
  flags <- runGhc (Just libdir) getSessionDynFlags
  let fields = ["scope-semantic", "protected template", "rendered source", "retained:main:M:value:1", "item:digest"]
      owner = generatedScaffoldModuleName fields
      template = "{-# LANGUAGE OverloadedStrings #-}\nmodule Expr where\n__result = {{TURN}}\n"
  assertEqual "generated owner is stable for equal semantic inputs"
    owner (generatedScaffoldModuleName fields)
  unless (owner /= generatedScaffoldModuleName (fields ++ ["different generation"]))
    (fail "generated owner ignored a retained generation change")
  unless (owner /= generatedScaffoldModuleName (fields ++ ["different admission digest"]))
    (fail "generated owner ignored an admission digest change")
  unless (owner /= generatedScaffoldModuleName (fields ++ ["different rendered source"]))
    (fail "generated owner ignored a rendered source change")
  renamed <- either fail pure (renameScaffoldModuleHeader flags owner template)
  assertEqual "generated owner rename changes only the protected header"
    ("{-# LANGUAGE OverloadedStrings #-}\nmodule " ++ owner ++ " where\n__result = {{TURN}}\n") renamed
  case renameScaffoldModuleHeader flags owner (template ++ "-- module Expr where\n") of
    Left _ -> pure ()
    Right _ -> fail "generated owner rename accepted an ambiguous protected header"
  let commentMarkerOnly = "{-\nmodule Actual where\n-}\nmodule\n Actual\n where\nanswer = 42\n"
  case renameScaffoldModuleHeader flags owner commentMarkerOnly of
    Left _ -> pure ()
    Right _ -> fail "generated owner rename changed a comment instead of the parsed header"
  let remappedMarker = "{-\nmodule Actual where\n-}\n{-# LINE 1 \"<generated-module>\" #-}\nmodule\n       Actual\n where\nanswer = 42\n"
  case renameScaffoldModuleHeader flags owner remappedMarker of
    Left _ -> pure ()
    Right _ -> fail "generated owner rename authenticated a remapped logical location"
  let unicodePrefix = "{- λ雪🐟 module Decoy where -}\n"
  renamedUnicode <- either fail pure (renameScaffoldModuleHeader flags owner (unicodePrefix ++ template))
  assertEqual "scaffold physical position counts decoded characters"
    (unicodePrefix ++ "{-# LANGUAGE OverloadedStrings #-}\nmodule " ++ owner ++ " where\n__result = {{TURN}}\n") renamedUnicode
  let commentDecoy = "{-\nmodule Decoy where\n-}\n" ++ template
  renamedDecoy <- either fail pure (renameScaffoldModuleHeader flags owner commentDecoy)
  assertEqual "scaffold rename retains a comment decoy verbatim"
    ("{-\nmodule Decoy where\n-}\n{-# LANGUAGE OverloadedStrings #-}\nmodule " ++ owner ++ " where\n__result = {{TURN}}\n") renamedDecoy

  -- Compare with the two independent renders including authored header text,
  -- reserved-name collisions, default qualification and shifted import spans.
  forM_ ["",preambleDefaultDeclaration] $ \defaults -> do
    let wrapper name = unicodePrefix ++ unlines
          [ "{{CELL_PRAGMAS}}", "module " ++ name ++ " where", "import Prelude"
          , "{{CELL_IMPORTS}}", defaults ++ "{{CELL_DECLS}}"
          , "__tidepool_cell_check :: IO ()", "__tidepool_cell_check = do { {{CELL_BODY}} ; pure () }" ]
        checking = wrapper "CellCheck"
        authored = unlines
          [ "{-# LANGUAGE OverloadedStrings #-}", "import qualified Data.List as TidepoolResume"
          , "(\"module CellCheck where\", \"__tidepool_segment_check\")" ]
        reservation = replicate 64 'd'
        slots = [(0,ExpressionPlacement)]
    whole <- analyzeOrderedCellWithFlags flags checking authored >>= either (fail . show) pure
    plan <- case [segment | segment <- cellInferenceSegments whole
        , [item] <- [cellPlanItems segment], sbKind (cellAnalysisVerdict item) == KExpr] of
      [one] -> pure one
      _ -> fail "scaffold identity control needs a single expression segment"
    let render name = either fail pure (prepareTypedSegmentSource (BodyTemplate (wrapper name)) plan reservation slots)
    initial <- render "CellCheck"
    let expectedName = generatedScaffoldModuleName (fields ++ [reservation,preparedTypedSegmentSource initial])
    expected <- render expectedName
    (actualName,actual) <- either fail pure (prepareWorldTypedSegmentSource fields (BodyTemplate checking) plan reservation slots)
    assertEqual "typed scaffold owner" expectedName actualName
    assertEqual "typed scaffold plan" (preparedTypedSegmentPlan expected) (preparedTypedSegmentPlan actual)
    assertEqual "typed scaffold qualifier" (preparedTypedSegmentOperations expected) (preparedTypedSegmentOperations actual)
    assertEqual "typed scaffold template" (preparedTypedSegmentTemplate expected) (preparedTypedSegmentTemplate actual)
    assertEqual "typed scaffold bytes" (preparedTypedSegmentSource expected) (preparedTypedSegmentSource actual)
    assertEqual "typed scaffold offsets" (preparedTypedSegmentLineOffset expected) (preparedTypedSegmentLineOffset actual)
    assertEqual "typed scaffold imports" (preparedTypedSegmentImports expected) (preparedTypedSegmentImports actual)

-- The chosen owner is the oracle; generated trivia and header layouts must
-- never create another owner. This does not compare two calls to GHC's parser.
data HeaderScenario = HeaderScenario [Int] Int Int deriving Show

instance QC.Arbitrary HeaderScenario where
  arbitrary = HeaderScenario <$> QC.listOf (QC.chooseInt (0, 4))
    <*> QC.chooseInt (0, 4) <*> QC.chooseInt (0, 3)
  shrink (HeaderScenario trivia shape owner) =
    [HeaderScenario simpler shape owner | simpler <- QC.shrinkList (const []) trivia]
    ++ [HeaderScenario trivia smaller owner | smaller <- QC.shrink shape, smaller >= 0]
    ++ [HeaderScenario trivia shape smaller | smaller <- QC.shrink owner, smaller >= 0]

headerScenarioSource :: HeaderScenario -> (String, String)
headerScenarioSource (HeaderScenario trivia shape owner) = (name, prefix ++ header ++ body)
  where
    name = ["Actual", "Actual.Deep", "Actual_17", "Actual'"] !! owner
    prefix = concatMap (["\n", "-- module LineDecoy where\n", "{-\nmodule BlockDecoy where\n-}\n",
      "{- outer {- module NestedDecoy where -} trailing -}\n",
      "{-| module DocDecoy where -}\n"] !!) trivia
    header = ["module " ++ name ++ " where\n",
      "module\t" ++ name ++ "\twhere\n",
      "module\n  " ++ name ++ "\n  where\n",
      "module " ++ name ++ " (answer) where\n",
      "module {- module InlineDecoy where -} " ++ name ++ " where\n"] !! shape
    body = "answer :: String\nanswer = \"module BodyDecoy where\"\n"

moduleHeaderProperties :: IO ()
moduleHeaderProperties = do
  libdir <- getLibdir
  flags <- runGhc (Just libdir) getSessionDynFlags
  let witness = "{-\nmodule Decoy where\n-}\nmodule Actual where\nanswer = 42\n"
  assertEqual "comment decoy cannot select the module owner"
    (Right (Just "Actual")) (extractModuleName flags witness)
  assertEqual "headerless source has no explicit declaration"
    (Right Nothing) (extractModuleName flags "answer = 42\n")
  let postQualifiedImport = "module Actual where\nimport Prelude qualified\nanswer = 42\n"
  assertEqual "header parsing consumes effective extension flags"
    (Right (Just "Actual")) (extractModuleName (xopt_set flags ImportQualifiedPost) postQualifiedImport)
  case extractModuleName (xopt_unset flags ImportQualifiedPost) postQualifiedImport of
    Left _ -> pure ()
    Right _ -> fail "header parser ignored disabled ImportQualifiedPost"
  forM_ ["module where\n", "module Actual ( where\n", "{- unterminated"] $ \source ->
    case extractModuleName flags source of
      Left _ -> pure ()
      Right accepted -> fail ("malformed header was accepted: " ++ show (source,accepted))
  result <- QC.quickCheckWithResult QC.stdArgs {QC.maxSuccess=500} $ \scenario@(HeaderScenario trivia shape owner) ->
    let (name,source) = headerScenarioSource scenario
    in QC.checkCoverage
      $ QC.cover 10 (2 `elem` trivia) "block decoy"
      $ QC.cover 10 (3 `elem` trivia) "nested comment"
      $ QC.cover 10 (shape == 1) "tabbed header"
      $ QC.cover 10 (shape == 2) "multiline header"
      $ QC.cover 10 (shape == 3) "export list"
      $ QC.cover 10 (owner == 1) "hierarchical owner"
      $ QC.counterexample source (extractModuleName flags source QC.=== Right (Just name))
  unless (QC.isSuccess result) (fail "generated header identity property failed")

-- Exercise both ordinary and resident consumers. The same source path can
-- acquire a different owner after preprocessing or a successful replacement.
moduleHeaderCompilation :: IO ()
moduleHeaderCompilation = bracket temporary removeDirectoryRecursive $ \root -> do
  let path = root </> "DifferentBasename.hs"
      examples =
        [ ("Actual", "{-\nmodule Decoy where\n-}\nmodule Actual where\nresult = 41 :: Int\n")
        , ("Actual.Deep", "module\n Actual.Deep (result)\n where\nresult = 42 :: Int\n")
        , ("Main", "main :: IO ()\nmain = pure ()\nresult = 43 :: Int\n")
        , ("CppActual", "{-# LANGUAGE CPP #-}\n#if 0\nmodule CppDecoy where\n#else\nmodule CppActual where\n#endif\nresult = 44 :: Int\n")
        ]
      assertOwner expected prepared = assertEqual "compiled owner is the GHC source owner" expected
        (moduleNameString (moduleName (tcg_mod (prTargetTcGblEnv (pprPipelineResult prepared)))))
  writeFile path (snd (head examples))
  runPipelineSelected PreparedStg path [root] >>= assertOwner "Actual"
  withResidentPipelineSelectedRequests [root] $ \runRequest -> do
    forM_ examples $ \(expected,source) -> do
      writeFile path source
      runRequest (pure ()) $ \compiler ->
        compiler PreparedStg mempty GeneralCompile Nothing path [root] Nothing >>= assertOwner expected
    writeFile path "module where\nresult = 45 :: Int\n"
    rejected <- try (runRequest (pure ()) $ \compiler ->
      compiler CheckedEnvironment mempty GeneralCompile Nothing path [root] Nothing)
      :: IO (Either SomeException CheckedEnvironmentResult)
    case rejected of
      Left _ -> pure ()
      Right _ -> fail "malformed source header reached a successful compiler result"
    writeFile path (snd (head examples))
    runRequest (pure ()) $ \compiler ->
      compiler PreparedStg mempty GeneralCompile Nothing path [root] Nothing >>= assertOwner "Actual"
  where
    temporary = do
      parent <- getTemporaryDirectory
      (path, handle) <- openTempFile parent "tidepool-module-header"
      hClose handle
      removeFile path
      createDirectory path
      pure path

dependencyQualifierChecks :: IO ()
dependencyQualifierChecks = do
  let spellings =
        [ (DependencyUnqualified, "none")
        , (DependencyOtherUnit "package-owner", "other:package-owner")
        , (DependencyThisUnit "main", "this:main")
        , (DependencyThisUnit "other:main", "this:other:main")
        ]
  forM_ spellings $ \(qualifier, wire) -> do
    assertEqual "dependency qualifier wire spelling" wire (renderDependencyQualifier qualifier)
    assertEqual "dependency qualifier admission" (Just qualifier) (parseDependencyQualifier wire)
  assertEqual "dependency qualifier order preserves canonical wire rows"
    (sort (map snd spellings))
    (map renderDependencyQualifier (sort (map fst spellings)))
  forM_ ["", "none:", "this:", "other:", "main", "OTHER:main"] $ \wire ->
    assertEqual "invalid dependency qualifier rejected" Nothing (parseDependencyQualifier wire)
  let evidence = DependencyEvidence True True []
        [DependencyResolution qualifier "Owner" False Nothing [] | (qualifier, _) <- spellings]
        [] [DependencyModule "main" "Consumer" False "/Consumer.hs"
          [DependencyImport qualifier "Owner" False Nothing | (qualifier, _) <- spellings]
          ProductReady]
      resolution wire = "{\"qualifier\":\"" ++ wire
        ++ "\",\"module\":\"Owner\",\"boot\":false,\"selected\":null,\"candidates\":[]}"
      imported wire = "{\"qualifier\":\"" ++ wire
        ++ "\",\"module\":\"Owner\",\"boot\":false,\"selected\":null}"
      expected = "{\"version\":4,\"cache_safe\":true,\"selection_complete\":true,\"sources\":[],\"resolutions\":["
        ++ intercalate "," (map (resolution . snd) spellings)
        ++ "],\"packages\":[],\"modules\":[{\"unit\":\"main\",\"module\":\"Consumer\""
        ++ ",\"boot\":false,\"source\":\"/Consumer.hs\",\"imports\":["
        ++ intercalate "," (map (imported . snd) spellings) ++ "],\"product\":\"ready\"}]}"
  assertEqual "dependency evidence retains version 4 qualifier bytes" (TE.encodeUtf8 (Text.pack expected)) (encodeDependencyEvidence evidence)
  -- These bytes are carried verbatim by both the file writer and compilation receipts.
  let special = "\\\"\n\r\t\b\f\x001f\x0000λ😀\xd800"
      escaped = "\\\\\\\"\\n\\r\\t\\u0008\\u000c\\u001f\\u0000λ😀\xfffd"
      empty = DependencyEvidence False False [] [] [] []
      packet value = TE.encodeUtf8 (Text.pack ("{\"version\":4,\"cache_safe\":false"
        ++ ",\"selection_complete\":false,\"sources\":[],\"resolutions\":[],\"packages\":[\""
        ++ value ++ "\"],\"modules\":[]}"))
  assertEqual "dependency strings retain canonical escaping and UTF-8 scalar replacement"
    (packet escaped) (encodeDependencyEvidence (empty {dependencyPackages=[special]}))
  putStrLn "dependency qualifiers: admission and unchanged evidence encoding passed"

requestOwnedParserDefaults :: IO ()
requestOwnedParserDefaults = do
  flags <- defaultParserDynFlags
  declaration <- declarationSourceWithTemplateFlags flags checkTemplate
    "import Data.List\nanswer = sort []\n"
  case declaration of
    Right source -> assertEqual "request-owned parser defaults imports" 1
      (length (prologueImports (declarationPrologue source)))
    Left failure -> fail ("request-owned parser defaults: " ++ renderCellSplitError failure)

functionValueInterfaceCompilation :: IO ()
functionValueInterfaceCompilation = bracket temporary removeDirectoryRecursive $ \root -> do
  let path = root </> "FunctionValueProducer.hs"
  writeFile path "module FunctionValueProducer where\n__result :: IO (() -> Int)\n__result = pure (\\() -> (42 :: Int))\n"
  prepared <- runPipelineSelected PreparedStg path [root]
  bound <- mkBoundBinders ["captured"] 1 root (pprPipelineResult prepared)
  case bound of
    [binder] | bbTier binder == RetainOpaque -> pure ()
    _ -> fail "function-returning native producer did not retain its thin Val interface"
  where
    temporary = do
      parent <- getTemporaryDirectory
      (path,handle) <- openTempFile parent "tidepool-function-value-iface"
      hClose handle
      removeFile path
      createDirectory path
      pure path

fixtureBindingType :: String -> TcGblEnv -> IO Type
fixtureBindingType name environment = case
    [varType identifier | identifier <- typeEnvIds (tcg_type_env environment)
      , getOccString identifier == name
      , nameModule_maybe (varName identifier) == Just (tcg_mod environment)] of
  [ty] -> pure ty
  _ -> fail ("missing or ambiguous original fixture binding: " ++ name)

-- Exercise the tier issuer and later thin-interface consumer with the real
-- GHC sigma type, rather than deriving expected tiers from rendered text.
sigmaValueInterfaceCompilation :: IO ()
sigmaValueInterfaceCompilation = bracket temporary removeDirectoryRecursive $ \root -> do
  let producerPath = root </> "SigmaValueProducer.hs"
      fixturePath = "test-cell-splitter/fixtures/sigma-retention/SigmaValueProducer.hs"
      owner = SessionModule ValMod (Generation 1)
      scope = SessionScope root [owner] Nothing Nothing
  copyFile fixturePath producerPath
  prepared <- runPipelineSelected PreparedStg producerPath [root]
  let result = pprPipelineResult prepared
      environment = prTargetTcGblEnv result
  forM_ [("scalar", True), ("plain", False), ("function", True)
        , ("boxedEquality", True), ("erased", False)
        , ("nested", True), ("nestedErased", False), ("recursive", True)] $ \(name, expected) -> do
    ty <- fixtureBindingType name environment
    assertEqual ("runtime closure classification: " ++ name) expected
      (isClosureType ty)
  actionType <- fixtureBindingType "__result" environment
  let (actionBinders, actionPredicates, _) = tcSplitSigmaTy actionType
  assertEqual "producer action has no outer forall" 0 (length actionBinders)
  assertEqual "producer action takes no dictionaries" 0 (length actionPredicates)
  assertEqual "rank-N result contains a dictionary closure" True
    (isClosureType (stripMonadHead actionType))
  let targetOwner = tcg_mod environment
  finalized <- maybe (fail "sigma producer has no finalized Core owner") pure
    (Map.lookup (moduleName targetOwner) (pprFinalizedModules prepared))
  unless (mi_module (hm_iface (finalizedHomeModInfo finalized)) == targetOwner) $
    fail "sigma producer finalized Core has another owner"
  scalarRhs <- case [rhs | (identifier, rhs) <- Core.flattenBinds (cg_binds (finalizedTidyGuts finalized))
                        , getOccString identifier == "scalar"] of
    [rhs] -> pure rhs
    _ -> fail "producer did not retain its original scalar Core binding"
  let (scalarArguments, _) = Core.collectBinders scalarRhs
  unless (any (\argument -> isId argument && not (isCoVar argument)
                         && isPredTy (varType argument)) scalarArguments)
    (fail "scalar Core has no runtime dictionary argument")
  assertEqual "primitive equality evidence erases" False
    (isClosureType (mkInvisFunTys [mkPrimEqPred intTy intTy] intTy))
  binders <- mkBoundBinders ["capturedNumber"] 1 root result
  case binders of
    [binder] -> assertEqual "genuine rank-N value is retained opaque" RetainOpaque (bbTier binder)
    _ -> fail "sigma producer did not issue exactly one captured binder"
  -- Separate authored consumers select distinct Num dictionaries from the same
  -- persisted value using the wrapper's source-declared rank-N accessor.
  forM_ ["Int", "Double"] $ \numberType -> do
    let consumerPath = root </> ("SigmaValue" ++ numberType ++ ".hs")
    writeFile consumerPath (unlines
      [ "module SigmaValue" ++ numberType ++ " where"
      , "import " ++ showSDocUnsafe (ppr (renderSessionModule owner)) ++ " (capturedNumber)"
      , "import SigmaValueProducer (sigmaNumber)"
      , "__result :: " ++ numberType
      , "__result = sigmaNumber capturedNumber + 2"
      ])
    _ <- runPipelineSessionSelected (PreparedProducts Nothing) mempty GeneralCompile
      (Just scope) consumerPath [root] Nothing
    pure ()
  where
    temporary = do
      parent <- getTemporaryDirectory
      (path, handle) <- openTempFile parent "tidepool-sigma-value-iface"
      hClose handle
      removeFile path
      createDirectory path
      pure path

-- Constructor dictionaries are physical worker fields, even though they
-- are absent from the source-level argument list. Only stored closures need
-- opaque retention; boxed equality data and erased coercions remain distinct.
constructorEvidenceClassification :: IO ()
constructorEvidenceClassification = bracket temporary removeDirectoryRecursive $ \root -> do
  let path = root </> "ConstructorEvidenceProducer.hs"
  copyFile "test-cell-splitter/fixtures/sigma-retention/ConstructorEvidenceProducer.hs" path
  prepared <- runPipelineSelected PreparedStg path [root]
  let result = pprPipelineResult prepared
      environment = prTargetTcGblEnv result
      bindingType name = fixtureBindingType name environment
      constructorFields ty = case splitTyConApp_maybe ty of
        Just (constructor, _) -> pure (concatMap dataConRepArgTys (tyConDataCons constructor))
        _ -> fail "constructor evidence fixture has no nominal type"
  forM_ [("some", True), ("number", True), ("equality", False)
        , ("primitive", False), ("plain", False), ("function", True)
        , ("numScalar", True), ("forallOnly", False), ("boxedScalar", True)] $ \(name, expected) -> do
    ty <- bindingType name
    assertEqual ("physical closure classification: " ++ name) expected (isClosureType ty)
  forM_ ["some", "number"] $ \name -> do
    fields <- bindingType name >>= constructorFields
    unless (any (\(Scaled _ field) -> isPredTy field && not (isCoVarType field)
                && isClosureType field) fields)
      (fail ("constructor has no real stored dictionary closure: " ++ name))
  equalityFields <- bindingType "equality" >>= constructorFields
  unless (any (\(Scaled _ field) -> isPredTy field && not (isCoVarType field)) equalityFields)
    (fail "boxed equality control has no stored dictionary")
  primitive <- bindingType "primitive"
  case splitTyConApp_maybe primitive of
    Just (constructor, _) -> unless
      (any (any isCoVarType . dataConTheta) (tyConDataCons constructor))
      (fail "GADT control has no actual primitive equality evidence")
    _ -> fail "primitive equality control has no nominal type"
  assertEqual "primitive equality sigma stays erased" False
    (isClosureType (mkInvisFunTys [mkPrimEqPred intTy intTy] intTy))
  binders <- mkBoundBinders ["capturedSome"] 1 root result
  case binders of
    [binder] -> assertEqual "constructor dictionary closure retained opaque" RetainOpaque (bbTier binder)
    _ -> fail "constructor producer did not issue exactly one actual capture"
  where
    temporary = do
      parent <- getTemporaryDirectory
      (path, handle) <- openTempFile parent "tidepool-constructor-evidence"
      hClose handle
      removeFile path
      createDirectory path
      pure path

-- A genuinely published thin value interface remains a type dependency in the
-- next cell. Its consumed bytes must survive mutation of the session path.
sessionValueFinalizedDependency :: IO ()
sessionValueFinalizedDependency = bracket temporary removeDirectoryRecursive $ \root -> do
  let producerPath = root </> "ValueProducer.hs"
      consumerPath = root </> "ValueConsumer.hs"
      owner = SessionModule ValMod (Generation 1)
      scope = SessionScope root [owner] Nothing Nothing
      valuePath = sessionHiPath root owner
  writeFile producerPath "module ValueProducer where\n__result :: IO (() -> Int)\n__result = pure (\\() -> (42 :: Int))\n"
  producer <- runPipelineSelected PreparedStg producerPath [root]
  _ <- mkBoundBinders ["captured"] 1 root (pprPipelineResult producer)
  consumedBytes <- BS.readFile valuePath
  writeFile consumerPath (unlines
    [ "module ValueConsumer where"
    , "import " ++ showSDocUnsafe (ppr (renderSessionModule owner)) ++ " (captured)"
    , "__result :: Int"
    , "__result = captured ()"
    ])
  prepared <- runPipelineSessionSelected (PreparedProducts Nothing) mempty GeneralCompile
    (Just scope) consumerPath [root] Nothing
  let result = pprPipelineResult prepared
      env = prHscEnv result
  (valueOwner, capturedBytes) <- case prInjectedSessionInterfaces result of
    [snapshot] -> pure (capturedSessionInterface snapshot)
    _ -> fail "later cell did not capture its one selected value interface"
  unless (capturedBytes == consumedBytes) (fail "injection captured different interface bytes")
  when (renderSessionModule owner `Map.member` pprFinalizedModules prepared)
    (fail "thin value interface was promoted to source finalization")
  -- A provisional HPT entry alone still cannot satisfy finalization.
  absent <- newOriginalInterfaceArtifacts env (pprFinalizedModules prepared) [] root
  missing <- originalInterfaceSha256 absent valueOwner
  unless (missing == Nothing) (fail "ambient HPT issued an original interface seal")
  let capture originals = captureFinalizedModuleArtifacts originals env
        (pprFinalizedModules prepared) (pprPackageImports prepared)
        (preparedFreshDependencies prepared) root
  refused <- try (capture absent) :: IO (Either SomeException FinalizedModuleArtifacts)
  case refused of
    Left _ -> pure ()
    Right _ -> fail "finalization accepted an absent value-dependency capture"
  removeFile valuePath
  removeFile (valuePath ++ ".packages")
  removeFile (valuePath ++ ".requirements")
  originals <- newPreparedOriginalInterfaceArtifacts prepared root
  retainedBytes <- originalInterfaceBytes originals valueOwner
  unless (retainedBytes == Just consumedBytes)
    (fail "original interface seal reread the mutable session path")
  sealed <- originalInterfaceSha256 originals valueOwner >>= maybe
    (fail "selected value interface has no dependency seal") pure
  beforeCapture <- sort <$> listDirectory root
  held <- capture originals
  afterCapture <- sort <$> listDirectory root
  unless (beforeCapture == afterCapture)
    (fail "held finalization capture wrote packet destination files")
  finalized <- materializeFinalizedModuleArtifacts root held
  let requirements = concatMap (Map.toList . localFinalizedRequirements)
        (Map.elems (finalizedLocalAdmissions finalized))
  unless (any (\((_, name), sha) -> name == moduleNameString (renderSessionModule owner)
            && sha == sealed) requirements)
    (fail "later source finalization omitted its exact thin value dependency")
  let selectedSeal = ((Text.pack "main",Text.pack (moduleNameString (renderSessionModule owner))),Text.pack sealed)
  unless (selectedSeal `elem` finalizedInterfaceSeals finalized
      && finalizedValueInterfaceSeals finalized == [selectedSeal])
    (fail "certificate closure omitted the selected captured value seal")
  unless (all ((/= moduleNameString (renderSessionModule owner)) . snd)
      (Map.keys (finalizedLocalAdmissions finalized)))
    (fail "type-only capture issued source/native authority")
  -- The versioned envelope carries the same immutable payload after removal
  -- of all three mutable input files, without manufacturing a source row.
  let encoded = toStrictByteString (encodeFinalizedModuleArtifacts finalized)
  when (BS.null encoded) (fail "captured value finalization envelope is empty")
  -- Decode the actual packet, rather than predicting its content-addressed
  -- filenames. Both source and type-only rows must be owned by the new root.
  let payload fields offset = case drop offset fields of
        TString path : TString sha : _ -> pure (Text.unpack path,Text.unpack sha)
        _ -> fail "captured payload descriptor is malformed"
      modulePayload (TList fields) | length fields == 11 = do
        ordinary <- mapM (payload fields) [3,6]
        core <- case fields !! 9 of
          TNull -> pure []
          TList descriptor -> (:[]) <$> payload descriptor 0
          _ -> fail "captured Core descriptor is malformed"
        pure (ordinary ++ core)
      modulePayload _ = fail "captured module row is malformed"
      valuePayload (TList fields) | length fields == 9 = mapM (payload fields) [2,5]
      valuePayload _ = fail "captured value row is malformed"
  payloads <- case deserialiseFromBytes decodeTerm (BSL.fromStrict encoded) of
    Right (remaining,TList [_,_,TList modules,TList values]) | BSL.null remaining, not (null values) ->
      concat <$> sequence (map modulePayload modules ++ map valuePayload values)
    _ -> fail "captured envelope lost its genuine type-only value row"
  let projected = root </> "projected-packet"
  moved <- materializeFinalizedModuleArtifacts projected finalized
  unless (toStrictByteString (encodeFinalizedModuleArtifacts moved) == encoded)
    (fail "packet custody changed captured descriptors or seals")
  movedAgain <- materializeFinalizedModuleArtifacts projected finalized
  unless (toStrictByteString (encodeFinalizedModuleArtifacts movedAgain) == encoded)
    (fail "identical packet materialization changed its evidence")
  forM_ payloads $ \(path,sha) -> do
    original <- BS.readFile (root </> path)
    owned <- BS.readFile (projected </> path)
    unless (owned == original && shaHex owned == sha)
      (fail "projected packet omitted or changed a captured payload")
  let (changedPath,_) = head payloads
  originalPayload <- BS.readFile (root </> changedPath)
  when (BS.null originalPayload) (fail "captured payload is empty")
  let changedOutput = BS.cons (BS.head originalPayload + 1) (BS.tail originalPayload)
  BS.writeFile (projected </> changedPath) changedOutput
  unchangedOrigin <- BS.readFile (root </> changedPath)
  unless (unchangedOrigin == originalPayload)
    (fail "packet output mutation also changed its independent original capture")
  conflicting <- try (materializeFinalizedModuleArtifacts projected finalized)
    `finally` BS.writeFile (projected </> changedPath) originalPayload
    :: IO (Either SomeException FinalizedModuleArtifacts)
  case conflicting of
    Left _ -> pure ()
    Right _ -> fail "conflicting existing packet bytes were replaced or accepted"
  _ <- materializeFinalizedModuleArtifacts projected finalized
  BS.appendFile (root </> changedPath) "changed"
  let changedPacket = root </> "changed-packet"
  changed <- materializeFinalizedModuleArtifacts changedPacket finalized
    `finally` BS.writeFile (root </> changedPath) originalPayload
  unless (toStrictByteString (encodeFinalizedModuleArtifacts changed) == encoded)
    (fail "origin mutation changed the captured packet evidence")
  retainedAfterMutation <- BS.readFile (changedPacket </> changedPath)
  unless (retainedAfterMutation == originalPayload)
    (fail "new packet custody reread the mutated origin instead of retained bytes")
  forM_ payloads $ \(path,_) -> removeFile (root </> path)
  let removedPacket = root </> "removed-origin-packet"
  _ <- materializeFinalizedModuleArtifacts removedPacket finalized
  forM_ payloads $ \(path,sha) -> do
    owned <- BS.readFile (projected </> path)
    reissued <- BS.readFile (removedPacket </> path)
    unless (shaHex owned == sha && reissued == owned)
      (fail "projected custody depended on the removed capture directory")
  -- Reinject an actually issued interface with altered nominal evidence. The
  -- source census and checking HPT still cannot authorize that sidecar.
  _ <- mkBoundBinders ["captured"] 1 root (pprPipelineResult producer)
  BS.writeFile (valuePath ++ ".requirements") (toStrictByteString
    (encodeListLen 1 <> encodeListLen 2 <> encodeString "main" <> encodeString "UnselectedNominalOwner"))
  (_, malformedCaptures) <- injectSessionScopeWithCaptures scope env
  malformedOriginals <- newOriginalInterfaceArtifactsWithSessionCaptures env
    (pprFinalizedModules prepared) [] malformedCaptures root
  malformed <- try (capture malformedOriginals) :: IO (Either SomeException FinalizedModuleArtifacts)
  case malformed of
    Left _ -> pure ()
    Right _ -> fail "captured value requirement sidecar overrode its decoded binding types"
  _ <- mkBoundBinders ["captured"] 1 root (pprPipelineResult producer)
  BS.appendFile (valuePath ++ ".packages") "changed"
  (_, malformedPackages) <- injectSessionScopeWithCaptures scope env
  packageOriginals <- newOriginalInterfaceArtifactsWithSessionCaptures env
    (pprFinalizedModules prepared) [] malformedPackages root
  invalidPackage <- try (capture packageOriginals) :: IO (Either SomeException FinalizedModuleArtifacts)
  case invalidPackage of
    Left _ -> pure ()
    Right _ -> fail "captured value accepted a changed owning package sidecar"
  removeFile (valuePath ++ ".packages")
  removeFile (valuePath ++ ".requirements")
  -- A different genuine capture for the same owner cannot replace selected bytes.
  replacement <- mkThinSessionIface env owner [(mkVarOcc "replacement", intTy)]
  writeSessionIface env root owner replacement
  (_, changed) <- injectSessionScopeWithCaptures scope env
  conflict <- try (newOriginalInterfaceArtifactsWithSessionCaptures env
    (pprFinalizedModules prepared) [] (prInjectedSessionInterfaces result ++ changed) root)
      :: IO (Either SomeException OriginalInterfaceArtifacts)
  case conflict of
    Left _ -> pure ()
    Right _ -> fail "conflicting selected session captures were accepted"
  -- Decoding bytes for another exact owner must not issue a snapshot.
  let otherOwner = SessionModule ValMod (Generation 2)
      otherPath = sessionHiPath root otherOwner
  createDirectoryIfMissing True (takeDirectory otherPath)
  BS.writeFile otherPath consumedBytes
  wrongOwner <- try (injectSessionIface root otherOwner env) :: IO (Either SomeException HscEnv)
  case wrongOwner of
    Left _ -> pure ()
    Right _ -> fail "session injection admitted another interface owner"
  where
    temporary = do
      parent <- getTemporaryDirectory
      (path, handle) <- openTempFile parent "tidepool-session-finalized-dependency"
      hClose handle
      removeFile path
      createDirectory path
      pure path

programOriginalImportsCompilation :: IO ()
programOriginalImportsCompilation = bracket temporary removeDirectoryRecursive $ \root -> do
  let originalDirectory = root </> "Tidepool" </> "Session" </> "Lib"
      first = originalDirectory </> "G1.hs"
      second = originalDirectory </> "G2.hs"
      shadow = originalDirectory </> "G3.hs"
      facade = originalDirectory </> "G0.hs"
      target = root </> "ProgramOriginalConsumer.hs"
  createDirectoryIfMissing True originalDirectory
  writeFile first (unlines
    [ "{-# LANGUAGE DuplicateRecordFields #-}"
    , "module Tidepool.Session.Lib.G1 (a,T(..),RecordA(..),RecordB(..)) where"
    , "data T = Old", "data RecordA = RecordA {field :: Int}", "data RecordB = RecordB {field :: Int, summary :: Int}"
    , "a :: Int", "a = 1", "__result = (0 :: Int)" ])
  writeFile second "module Tidepool.Session.Lib.G2 (b,c) where\nb :: Int\nb = 2\nc :: Int\nc = 3\n__result = (0 :: Int)\n"
  writeFile shadow (unlines
    [ "module Tidepool.Session.Lib.G3 (a,T(..),RecordA(..),summary) where"
    , "data T = New", "data RecordA = RecordA {field :: Bool}"
    , "a :: Bool", "a = True", "summary :: Int -> Int", "summary value = value + 1", "__result = (0 :: Int)" ])
  writeFile facade (unlines
    [ "module Tidepool.Session.Lib.G0 (module Tidepool.Session.Lib.G1,module Tidepool.Session.Lib.G2) where"
    , "import Tidepool.Session.Lib.G1", "import Tidepool.Session.Lib.G2" ])
  writeFile (root </> "ExternalFields.hs") (unlines
    [ "module ExternalFields (RecordC(..)) where", "data RecordC = RecordC {field :: Int}" ])
  let source body = unlines
        [ "{-# LANGUAGE PackageImports, DuplicateRecordFields #-}"
        , "module ProgramOriginalConsumer where"
        , "import Tidepool.Session.Lib.G1"
        , "import Tidepool.Session.Lib.G2"
        , "import Tidepool.Session.Lib.G2 as Restricted (b)"
        , "import Tidepool.Session.Lib.G3"
        , "import Tidepool.Session.Lib.G0"
        , "import ExternalFields"
        , "c :: Int"
        , "c = 30"
        , "__result :: (Bool,Int)"
        , "__result = " ++ body
        ]
  writeFile target (source "(Tidepool.Session.Lib.G3.a,Tidepool.Session.Lib.G1.a + Tidepool.Session.Lib.G2.b)")
  withResidentPipelineSelectedRequests [root] $ \runRequest -> do
    rendered <- runRequest (pure ()) $ \compiler -> do
      checked <- compiler CheckedEnvironment mempty GeneralCompile Nothing target [root] Nothing
      let environment = crHscEnv checked
      inventories <- mapM (\owner -> do
        original <- maybe (fail "original Lib interface is absent") pure (lookupHpt (hsc_HPT environment) (mkModuleName owner))
        let iface = hm_iface original
        exports <- interfaceExports environment iface
        pure (mi_module iface,mi_iface_hash (mi_final_exts iface),exports))
        ["Tidepool.Session.Lib.G0","Tidepool.Session.Lib.G3"]
      writeFile target (source "(a,Tidepool.Session.Lib.G1.a + b + c + Restricted.b + summary 4 + Tidepool.Session.Lib.G1.summary (RecordB 6 7))")
      libdir <- getLibdir
      transformed <- runGhc (Just libdir) $ do
        setSession environment
        targetSpec <- guessTarget target Nothing Nothing
        setTargets [targetSpec]
        _ <- depanal [] False
        summary <- getModSummary (mkModuleName "ProgramOriginalConsumer")
        parsed <- parseModule summary
        -- The inventory comes from the actual installed interfaces above;
        -- matching syntax DATA does not manufacture a declaration inventory.
        captured <- either (liftIO . fail . show) pure (captureImportSyntax (pm_parsed_source parsed))
        driver <- either (liftIO . fail . show) pure (matchDriverImports captured parsed)
        narrowed <- liftIO (refineParsedDeclarationImports environment
          (unannotatedModule (beginImportRefinement driver)))
        let inherited = ProgramDeclarationImports inventories Set.empty []
        composed <- liftIO (refineProgramDeclarationImports inherited environment narrowed)
        locallyRepeated <- liftIO (refineParsedDeclarationImports environment composed)
        repeated <- liftIO (refineProgramDeclarationImports inherited environment locallyRepeated)
        let observations native = [(importOccurrenceId occurrence,importOccurrenceDescriptor occurrence)
              | occurrence <- refinedImportOccurrences (nativeImportSyntax native)]
        unless (observations composed == observations locallyRepeated
            && observations composed == observations repeated)
          (fail "repeated declaration composition changed occurrence identities, clone count or selections")
        rawSource <- liftIO (readFile target)
        let capturedDemand flags path name sourceText = do
              recipe <- generatedCheckingTemplateRecipe flags (CheckedTemplateImports [] [])
                sourceText sourceText path name >>= either fail pure
              sourceOwner <- captureGeneratedScaffoldSource recipe path >>= either fail pure
              imports <- either fail pure (parseCapturedGeneratedImports flags sourceOwner)
              demand <- either (fail . show) pure (prepareModuleDemand imports)
              pure (imports,demand)
            requireProjectionRefusal label action = do
              result <- try action :: IO (Either TypedSegmentFailure ParsedModuleDemand)
              case result of
                Left ModuleDemandImportSourceMismatch -> pure ()
                Left failure -> fail (label ++ " refused for another reason: " ++ show failure)
                Right _ -> fail (label ++ " admitted an unrelated captured demand proof")
        (whole,demand) <- liftIO (capturedDemand (ms_hspp_opts summary) target "ProgramOriginalConsumer" rawSource)
        demandScope <- liftIO (newSegmentDemandScope environment (Map.singleton "b" ()))
        rawQuery <- liftIO (moduleInputOccurrences environment demandScope demand)
        unless (case rawQuery of Left (InputDemandRenameRejected diagnostics) -> any (("Ambiguous occurrence" `isInfixOf`) . dMessage) diagnostics; _ -> False)
          (fail "demand composition control omitted its raw conflicting declaration imports")
        projectedDemand <- liftIO (projectRefinedDemandImports whole driver (nativeImportSyntax repeated) demand)
        let qualifierName NoRawPkgQual = Nothing
            qualifierName (RawPkgQual literal) = Just (sl_fs literal)
            requestKey (name,qualifier,boot) = (name,qualifierName qualifier,boot)
        unless (map requestKey (moduleImportRequests projectedDemand) == map requestKey (moduleImportRequests demand))
          (fail "refined demand changed the captured source qualification requests")
        projectedQuery <- liftIO (moduleInputOccurrences environment demandScope projectedDemand)
        unless (projectedQuery == Right [("b",())])
          (fail ("demand query did not consume the same chronological declaration imports as final checking: " ++ show projectedQuery))
        liftIO $ do
          let changedSource = rawSource ++ "\n-- distinct captured bytes\n"
          (_,changedDemand) <- bracket_ (writeFile target changedSource) (writeFile target rawSource)
            (capturedDemand (ms_hspp_opts summary) target "ProgramOriginalConsumer" changedSource)
          requireProjectionRefusal "changed source bytes"
            (projectRefinedDemandImports whole driver (nativeImportSyntax repeated) changedDemand)
          let otherPath = root </> "OtherDemandConsumer.hs"
              otherSource = Text.unpack (Text.replace "module ProgramOriginalConsumer where"
                "module OtherDemandConsumer where" (Text.pack rawSource))
          writeFile otherPath otherSource
          (_,otherDemand) <- capturedDemand (ms_hspp_opts summary) otherPath "OtherDemandConsumer" otherSource
          requireProjectionRefusal "different captured root"
            (projectRefinedDemandImports whole driver (nativeImportSyntax repeated) otherDemand)
          let changedFlags = (if xopt ImportQualifiedPost (ms_hspp_opts summary) then xopt_unset else xopt_set)
                (ms_hspp_opts summary) ImportQualifiedPost
          (changedFlagsWhole,changedFlagsDemand) <- capturedDemand changedFlags
            target "ProgramOriginalConsumer" rawSource
          requireProjectionRefusal "different captured flags"
            (projectRefinedDemandImports whole driver (nativeImportSyntax repeated) changedFlagsDemand)
          requireProjectionRefusal "matched captured flags differ from driver"
            (projectRefinedDemandImports changedFlagsWhole driver (nativeImportSyntax repeated) changedFlagsDemand)
        facadeHome <- maybe (fail "facade field control has no exact installed owner") pure
          (lookupHpt (hsc_HPT environment) (mkModuleName "Tidepool.Session.Lib.G0"))
        facadeImport <- case [declaration
            | L _ declaration <- hsmodImports (unLoc (pm_parsed_source (nativeParsedModule composed)))
            , unLoc (ideclName declaration) == mkModuleName "Tidepool.Session.Lib.G0"
            , ideclQualified declaration == NotQualified] of
          [declaration] -> pure declaration
          _ -> fail "facade field control lost its unique unqualified descendant"
        facadeSelection <- either fail pure (selectedImportNames (mi_exports (hm_iface facadeHome))
          (ideclImportList facadeImport))
        unless ([unpackFS parent | name <- facadeSelection, Just parent <- [fieldOcc_maybe (nameOccName name)]]
            == ["RecordB"])
          (fail "generated parent-bearing field selection reacquired another record parent's field")
        let parseImports imports = do
              let importSource = unlines ("module ProgramOriginalConsumer where" : imports ++ ["__result = ()"])
              rawParsed <- parseModule summary {ms_hspp_buf=Just (stringToStringBuffer importSource)}
              rawCapture <- either (liftIO . fail . show) pure (captureImportSyntax (pm_parsed_source rawParsed))
              rawDriver <- either (liftIO . fail . show) pure (matchDriverImports rawCapture rawParsed)
              pure (unannotatedModule (beginImportRefinement rawDriver))
            baseline = ["import Tidepool.Session.Lib.G0", "import Tidepool.Session.Lib.G3"]
            refuse label expected selected imports = do
              native <- parseImports imports
              refused <- liftIO (try (refineProgramDeclarationImports inherited {inheritedDeclarations = selected} environment native)
                :: IO (Either SomeException NativeParsedModule))
              case refused of
                Left failure | expected `isInfixOf` displayException failure -> pure ()
                Left failure -> fail (label ++ " refused for another reason: " ++ displayException failure)
                Right _ -> fail (label ++ " substituted another import for the captured direct wildcard")
        -- Every refusal uses the same actual installed owners as this valid
        -- control. Only the captured import premise or owner input changes.
        control <- parseImports baseline
        _ <- liftIO (refineProgramDeclarationImports inherited environment control)
        -- The same prefix redeclares a. The inherited facade, a direct alias
        -- and implicit Prelude must still expose b and id only when qualified.
        lostControl <- parseImports (baseline ++
          [ "import Tidepool.Session.Lib.G2 as Legacy (b)"
          , "probe :: (Bool,Int,Int)"
          , "probe = (a, Prelude.id Legacy.b, Tidepool.Session.Lib.G0.b)"
          ])
        let shadowed = ProgramDeclarationImports
              { inheritedDeclarations = take 1 inventories
              , unavailableValueNames = Set.fromList ["a","b","id"]
              , prefixDeclarations = drop 1 inventories
              }
        restored <- liftIO (refineProgramDeclarationImports shadowed environment lostControl)
        restoredTypecheck <- typecheckNativeModule restored
        let (restoredScope,_) = tm_internals_ restoredTypecheck
            names = concatMap greRdrNames (globalRdrEnvElts (tcg_rdr_env restoredScope))
            visible name = mkRdrUnqual (mkVarOcc name) `elem` names
        unless (visible "a" && not (visible "b" || visible "id"))
          (fail "recovered value shadows must precede same-cell declarations and preserve qualified history")
        forM_
          [ ("explicit", "import Tidepool.Session.Lib.G3 (a)", "wildcard")
          , ("hiding", "import Tidepool.Session.Lib.G3 hiding (a)", "wildcard")
          , ("aliased", "import Tidepool.Session.Lib.G3 as Alias", "one direct original import")
          , ("package", "import \"main\" Tidepool.Session.Lib.G3", "one direct original import")
          , ("SOURCE", "import {-# SOURCE #-} Tidepool.Session.Lib.G3", "one direct original import")
          , ("qualified", "import qualified Tidepool.Session.Lib.G3", "one direct original import")
          ] $ \(label,imported,reason) -> refuse label reason inventories [head baseline,imported]
        refuse "missing" "one direct original import" inventories [head baseline]
        refuse "duplicate occurrence" "one direct original import" inventories (baseline ++ [last baseline])
        refuse "restricted beside qualified wildcard" "wildcard" inventories
          [head baseline,"import Tidepool.Session.Lib.G3 (a)","import qualified Tidepool.Session.Lib.G3"]
        refuse "duplicate owner" "owner is duplicated" (inventories ++ take 1 inventories) baseline
        refuse "incomplete inventory" "complete original export inventory"
          [(owner,fingerprint,drop 1 groups) | (owner,fingerprint,groups) <- inventories] baseline
        bareFields <- parseImports ["import Tidepool.Session.Lib.G1 (field)"]
        original <- maybe (fail "field selection control has no installed original") pure
          (lookupHpt (hsc_HPT environment) (mkModuleName "Tidepool.Session.Lib.G1"))
        case hsmodImports (unLoc (pm_parsed_source (nativeParsedModule bareFields))) of
          [L _ declaration] -> do
            selected <- either fail pure (selectedImportNames (mi_exports (hm_iface original)) (ideclImportList declaration))
            unless (sort [unpackFS parent | name <- selected, Just parent <- [fieldOcc_maybe (nameOccName name)]]
                == ["RecordA","RecordB"] && length selected == 2)
              (fail "authored bare field import lost GHC's multiple-parent selection")
          _ -> fail "bare field control has no unique captured import"
        -- Consume the actual refined AST, including the local narrowing and
        -- facade reexports, rather than compiling the unchanged source parent.
        typed <- typecheckNativeModule repeated
        let (checkedImports,_) = tm_internals_ typed
            owners parent = [moduleNameString (moduleName owner)
              | entry <- globalRdrEnvElts (tcg_rdr_env checkedImports)
              , mkRdrUnqual (mkRecFieldOcc (mkFastString parent) "field") `elem` greRdrNames entry
              , Just owner <- [nameModule_maybe (greName entry)]]
        unless (owners "RecordA" == ["Tidepool.Session.Lib.G3"]
            && owners "RecordB" == ["Tidepool.Session.Lib.G1"]
            && owners "RecordC" == ["ExternalFields"])
          (fail "composed field selections lost their exact record-parent winners or facade reexports")
        pure repeated
      let transformedSource = pm_parsed_source (nativeParsedModule transformed)
          imports = map unLoc (hsmodImports (unLoc transformedSource))
          originalOwner = mkModuleName "Tidepool.Session.Lib.G0"
          restricted = [declaration | declaration <- imports
            , unLoc (ideclName declaration) == mkModuleName "Tidepool.Session.Lib.G2"
            , (unLoc <$> ideclAs declaration) == Just (mkModuleName "Restricted")]
          direct = [declaration | declaration <- imports
            , unLoc (ideclName declaration) == originalOwner
            , ideclAs declaration == Nothing, ideclQualified declaration == NotQualified]
          selectedValues :: ImportDecl GhcPs -> Maybe [String]
          selectedValues declaration = case ideclImportList declaration of
            Just (Exactly,entries) -> Just [occNameString (rdrNameOcc (ieWrappedName (unLoc wrapped)))
              | entry <- unLoc entries, IEVar _ wrapped _ <- [unLoc entry]
              , rdrNameOcc (ieWrappedName (unLoc wrapped)) `elem` map mkVarOcc ["a","b","c"]]
            _ -> Nothing
      unless ([selectedValues declaration | declaration <- restricted
            , ideclQualified declaration == NotQualified] == [Just []]
          && [selectedValues declaration | declaration <- restricted
            , ideclQualified declaration == QualifiedPre] == [Just ["b"]]
          && case direct of
            [declaration] -> fmap sort (selectedValues declaration) == Just ["b"]
            _ -> False)
        (fail "program winner pass widened a restricted alias or lost the direct winner selection")
      unless (any ((== SyntheticPrelude) . importOccurrenceLineage)
          (refinedImportOccurrences (nativeImportSyntax transformed))
          && any (\declaration -> unLoc (ideclName declaration) == mkModuleName "Prelude"
            && ideclImplicit (ideclExt declaration)) imports)
        (fail "actual refined module lost its synthetic implicit Prelude evidence")
      -- GHC's diagnostic printer emits '(implicit)' for synthetic imports.
      -- Make only the source-printing copy explicit; the checked AST and its
      -- occurrence lineage above retain their actual compiler metadata.
      let explicit :: LImportDecl GhcPs -> LImportDecl GhcPs
          explicit located@(L location declaration)
            | unLoc (ideclName declaration) == mkModuleName "Prelude"
            , ideclImplicit (ideclExt declaration) = L location declaration
                {ideclExt = (ideclExt declaration) {ideclImplicit = False}}
            | otherwise = located
          printable = case transformedSource of
            L location syntax -> L location syntax {hsmodImports = map explicit (hsmodImports syntax)}
          rendered = "{-# LANGUAGE PatternSynonyms #-}\n" ++ showSDocUnsafe (ppr printable)
      _ <- evaluate (length rendered)
      pure rendered
    let positiveSource = rendered ++ "\n__legacy = Tidepool.Session.Lib.G1.Old\n"
    writeFile target positiveSource
    positive <- try (runRequest (pure ()) $ \compiler ->
        void (compiler CheckedEnvironment mempty GeneralCompile Nothing target [root] Nothing))
      :: IO (Either SourceError ())
    case positive of
      Left failure ->
        -- Retain this small compiler input in the counted test's failure log
        -- before temporary-directory cleanup; cap unexpected fixture growth.
        let (prefix,suffix) = splitAt 4096 positiveSource
            ending = if null suffix then "" else "\n[rendered source truncated at 4096 characters]"
        in fail ("refined source compiler check failed:\n" ++ displayException failure
          ++ "\nRendered compiler input:\n" ++ prefix ++ ending)
      Right () -> pure ()
    writeFile target (rendered ++ "\n__aliasLeak = Restricted.c\n")
    aliasRefusal <- try (runRequest (pure ()) $ \compiler ->
        void (compiler CheckedEnvironment mempty GeneralCompile Nothing target [root] Nothing))
      :: IO (Either SourceError ())
    case aliasRefusal of
      Left failure -> unless (any (\diagnostic ->
          "Restricted.c" `isInfixOf` dMessage diagnostic
            && any (`isInfixOf` dMessage diagnostic) ["not in scope","Not in scope","does not export"])
          (diagsFromSourceError failure))
        (fail "restricted alias refusal lost the actual missing-export diagnostic")
      Right _ -> fail "restricted original alias acquired another source winner"
    writeFile target (rendered ++ "\n__legacy = Old\n")
    rejected <- try (runRequest (pure ()) $ \compiler -> void (compiler CheckedEnvironment mempty GeneralCompile Nothing target [root] Nothing))
      :: IO (Either SomeException ())
    case rejected of
      Left _ -> pure ()
      Right _ -> fail "replacing a declaration head retained its old child unqualified"
  where
    temporary = do
      parent <- getTemporaryDirectory
      (path,handle) <- openTempFile parent "tidepool-program-originals"
      hClose handle
      removeFile path
      createDirectory path
      pure path

-- Serialized value interfaces carry the exact exported binder's fixity.
-- Nested same-spelling binders and captured expression-local operators have
-- different renamed identities and cannot supply that row.
sessionFixitiesCompilation :: IO ()
sessionFixitiesCompilation = bracket temporary removeDirectoryRecursive $ \root -> do
  let scopeRoot = root </> "session"
      build fixture generation binders expected = do
        let path = root </> fixture ++ ".hs"
            owner = SessionModule ValMod (Generation generation)
        readFile ("test-cell-splitter/fixtures/session-fixities" </> fixture ++ ".hs") >>= writeFile path
        prepared <- runPipelineSelected PreparedStg path [root]
        let result = pprPipelineResult prepared
        _ <- mkBoundBinders binders generation scopeRoot result
        hydrated <- injectSessionIface scopeRoot owner (prHscEnv result)
        iface <- maybe (fail "serialized value interface was not installed") (pure . hm_iface)
          (lookupHpt (hsc_HPT hydrated) (renderSessionModule owner))
        unless (mi_fixities iface == expected)
          (fail (fixture ++ " exported another binder's fixity"))
        pure owner
      check label owner expected = do
        let path = root </> label ++ ".hs"
            scope = SessionScope scopeRoot [owner] Nothing Nothing
        writeFile path (unlines ["module " ++ label ++ " where"
          , "import " ++ showSDocUnsafe (ppr (renderSessionModule owner)) ++ " (minus)"
          , "__result = 10 `minus` 3 `minus` 1"])
        checked <- runPipelineSessionSelected CheckedEnvironment mempty GeneralCompile
          (Just scope) path [root] Nothing
        case [body | FunBind { fun_id = name, fun_matches = MG { mg_alts = matches } }
                  <- (collectFixityData (tcg_rn_decls (crTargetTcGblEnv checked)) :: [HsBind GhcRn])
                  , occNameString (nameOccName (unLoc name)) == "__result"
                  , L _ Match { m_grhss = GRHSs { grhssGRHSs = [L _ (GRHS _ [] body)] } }
                  <- unLoc matches] of
          [body] -> valueOf owner body >>= assertEqual label expected
          _ -> fail "fixity consumer has no unique renamed result"
  right <- build "RightFixity" 1 ["minus"] [(mkVarOcc "minus", Fixity 5 InfixR)]
  check "RightConsumer" right 8
  left <- build "LeftFixity" 2 ["minus"] [(mkVarOcc "minus", Fixity 5 InfixL)]
  check "LeftConsumer" left 6
  defaultOwner <- build "DefaultFixity" 3 ["minus"] []
  check "DefaultConsumer" defaultOwner 6
  check "OlderCapturedConsumer" right 8
  _ <- build "CapturedFixity" 4 ["__observation"] []
  multi <- build "MultiFixity" 5 ["minus", "plus"]
    [(mkVarOcc "minus", Fixity 5 InfixR), (mkVarOcc "plus", Fixity 7 InfixL)]
  check "MultiConsumer" multi 8
  pure ()
  where
    valueOf :: SessionModule -> LHsExpr GhcRn -> IO Integer
    valueOf owner expression = case unLoc expression of
      HsPar _ inner -> valueOf owner inner
      HsOverLit _ OverLit { ol_val = HsIntegral literal } -> pure (il_value literal)
      OpApp _ left operator right -> do
        case unLoc operator of
          HsVar _ name -> unless
            (occNameString (nameOccName (unLoc name)) == "minus"
              && fmap moduleName (nameModule_maybe (unLoc name)) == Just (renderSessionModule owner))
            (fail "fixity consumer resolved another original binder")
          _ -> fail "fixity consumer has no resolved operator Name"
        (-) <$> valueOf owner left <*> valueOf owner right
      _ -> fail "fixity consumer changed its sample expression"
    temporary = do
      parent <- getTemporaryDirectory
      (path,handle) <- openTempFile parent "tidepool-session-fixities"
      hClose handle
      removeFile path
      createDirectory path
      pure path

collectFixityData :: (Data value, Typeable selected) => value -> [selected]
collectFixityData value = case cast value of
  Just selected -> [selected]
  Nothing -> concat (gmapQ collectFixityData value)

compilerDefaultRecipeChecks :: IO ()
compilerDefaultRecipeChecks = do
  flags <- defaultParserDynFlags
  let template = unlines
        [ "{-# LANGUAGE ImportQualifiedPost #-}"
        , "{{CELL_PRAGMAS}}"
        , "module CompilerDefaults where"
        , "import Prelude qualified as TidepoolCompilerDefaultInt"
        , "import Data.Text qualified as TidepoolCompilerDefaultText"
        , "{{CELL_IMPORTS}}"
        ] ++ preambleDefaultDeclaration ++ "{{CELL_DECLS}}\n{{CELL_BODY}}\n"
      authored = "import qualified Data.Text as TidepoolCompilerDefaultDouble\n"
        ++ "default (TidepoolCompilerDefaultDouble.Text)\n"
      wrappers = ["{{CELL_PRAGMAS}}", "{{CELL_IMPORTS}}", "{{CELL_DECLS}}", "{{CELL_BODY}}"]
  plan <- analyzeOrderedCellWithFlags flags template authored >>= either (fail . show) pure
  rendered <- either fail pure (renderCellCheckSource template plan)
  unless ("default (TidepoolCompilerDefaultIntX.Int, TidepoolCompilerDefaultDoubleX.Double, TidepoolCompilerDefaultTextX.Text)"
      `isInfixOf` rendered
      && "default (TidepoolCompilerDefaultDouble.Text)" `isInfixOf` rendered
      && all (not . (`isInfixOf` rendered)) wrappers) $
    fail "compiler default aliases collided with native import namespaces or rewrote an authored default"
  unless (case captureCompilerDefaultRecipe flags rendered of Left _ -> True; Right _ -> False) $
    fail "already qualified protected defaults were recaptured as authored defaults"
  -- A bare authored/default fixture does not issue a compiler default recipe.
  plain <- either fail pure (captureCompilerDefaultRecipe flags "module Plain where\nimport Prelude\ndefault (Int)\n")
  unchanged <- either fail pure (qualifyCompilerDefault plain [] "module Plain where\nimport Prelude\ndefault (Int)\n")
  unless (unchanged == "module Plain where\nimport Prelude\ndefault (Int)\n") $
    fail "compiler default recipe changed an authored declaration"
  forM_ ["module Malformed where\n" ++ preambleImportMarker ++ preambleDefaultMarker ++ "default (Text)\n"
    , "module Malformed where\n" ++ preambleImportMarker ++ preambleDefaultDeclaration
    , "module Malformed where\n" ++ preambleDefaultDeclaration ++ preambleDefaultMarker] $ \malformed ->
      unless (case captureCompilerDefaultRecipe flags malformed of Left _ -> True; Right _ -> False) $
        fail "malformed compiler default recipe silently became an authored default"
  let declarationTemplate = "{-# LANGUAGE StandaloneDeriving, DeriveGeneric #-}\nmodule DeclarationDefaults where\nimport Prelude\n"
        ++ preambleDefaultDeclaration ++ "{{TURN}}\n__result = ()\n"
  declarationPlan <- analyzeOrderedCellWithFlags flags declarationTemplate
    "import Data.List (sort)\ndata Shadow = Shadow\n" >>= either (fail . show) pure
  unless (any ((== ProtectedCompilerImport) . locatedImportIntent)
      (prologueImports (cellPlanPrologue declarationPlan))) $
    fail "declaration default regression lacks its generated imports"
  let declarationSource = DeclarationSource (cellPlanPrologue declarationPlan) (concatMap cellAnalysisSource (cellPlanItems declarationPlan))
  declaration <- either fail pure (renderDeclarationForTemplate declarationTemplate declarationSource)
  let noDefaultTemplate = "module DeclarationImports where\nimport Prelude\n{{CELL_IMPORTS}}\n__before = ()\n{{TURN}}\n"
      noDefaultSource = declarationSource
        { declarationPrologue = (declarationPrologue declarationSource)
            { prologueCompilerDefault = plain } }
  withoutDefault <- either fail pure (renderDeclarationForTemplate noDefaultTemplate noDefaultSource)
  let installerTemplate = "module InstallerImports where\nimport Prelude\n"
        ++ preambleImportMarker ++ "{{TURN}}\n"
  installerSource <- declarationSourceWithTemplateFlags flags installerTemplate
    "import Data.List (sort)\nresult = sort [2,1 :: Int]\n" >>= either (fail . show) pure
  installerRendered <- either fail pure (renderDeclarationForTemplate installerTemplate installerSource)
  unless (not ("default (" `isInfixOf` installerRendered)) $
    fail "import-only installer template acquired primitive defaults"
  forM_ [declaration, withoutDefault, installerRendered] $ \renderedDeclaration -> do
    declarationFlags <- templateParserFlags flags renderedDeclaration >>= either (fail . show) pure
    case unP Parser.parseModule (initParserState (initParserOpts declarationFlags)
        (stringToStringBuffer renderedDeclaration)
        (mkRealSrcLoc (mkFastString "<declaration-defaults>") 1 1)) of
      PFailed _ -> fail "declaration header placed authored/generated imports after declarations"
      POk _ parsed -> assertEqual "declaration header retains parsed prologue imports" True
        (mkModuleName "Data.List" `elem` map (unLoc . ideclName . unLoc) (hsmodImports (unLoc parsed)))
  case renderDeclarationForTemplate "module MissingImports where\n__before = ()\n{{TURN}}\n" noDefaultSource of
    Left failure | "lacks {{CELL_IMPORTS}}" `isInfixOf` failure -> pure ()
    _ -> fail "declaration template without an import slot accepted nonempty imports"
  let noImports = noDefaultSource
        { declarationPrologue = (declarationPrologue noDefaultSource) { prologueImports = [] } }
  _ <- either fail pure (renderDeclarationForTemplate "module NoImports where\n{{TURN}}\n" noImports)
  -- Parsed imports and defaults are independent observations. Vary namespace
  -- collisions and both template kinds through the real prologue/render owner.
  result <- QC.quickCheckWithResult QC.stdArgs { QC.maxSuccess = 80 }
    (QC.forAllShrink ((,) <$> QC.arbitrary <*> QC.chooseInt (0, 4)) QC.shrink $ \(protected, depth) ->
      QC.classify protected "protected defaults" $
      QC.classify (not protected) "import-only" $
      QC.classify (depth > 0) "alias collision" $ QC.ioProperty $ do
        let aliases = ["TidepoolCompilerDefault" ++ kind ++ replicate level 'X'
              | kind <- ["Int", "Double", "Text"], level <- [0 .. depth]]
            imports = concatMap (\alias -> "import qualified Data.Text as " ++ alias ++ "\n") aliases
            selectedTemplate = "module GeneratedDefaults where\nimport Prelude\n"
              ++ (if protected then preambleDefaultDeclaration else preambleImportMarker)
              ++ "{{TURN}}\n"
        selected <- declarationSourceWithTemplateFlags flags selectedTemplate
          (imports ++ "result = ()\n") >>= either (fail . show) pure
        renderedSource <- either fail pure (renderDeclarationForTemplate selectedTemplate selected)
        selectedFlags <- templateParserFlags flags renderedSource >>= either (fail . show) pure
        pure $ case unP Parser.parseModule (initParserState (initParserOpts selectedFlags)
            (stringToStringBuffer renderedSource)
            (mkRealSrcLoc (mkFastString "<generated-defaults>") 1 1)) of
          PFailed _ -> False
          POk _ parsed ->
            let importedAliases = [moduleNameString (unLoc alias)
                  | imported <- hsmodImports (unLoc parsed), Just alias <- [ideclAs (unLoc imported)]]
                defaultCount = length [() | declaration' <- hsmodDecls (unLoc parsed)
                  , DefD {} <- [unLoc declaration']]
            in all (`elem` importedAliases) aliases && defaultCount == (if protected then 1 else 0))
  unless (QC.isSuccess result) (fail "import slot/default recipe histories changed parsed authority")
  pure ()

orderedInferenceSegments :: IO ()
orderedInferenceSegments = do
  forM_ ["-fdefer-type-errors", "-fdefer-typed-holes", "-fdefer-out-of-scope-variables"] $ \option -> do
    deferred <- analyzeOrderedCell template ("{-# OPTIONS_GHC " ++ option ++ " #-}\npure missingName")
    case deferred of
      Left CellPrologueFailure {} -> pure ()
      _ -> fail ("ordered program accepted deferred errors: " ++ option)
  rejected <- analyzeOrderedCell template "let { infixr 5 `minus`; minus = (-) :: Int -> Int -> Int }\n10 `minus` 3 `minus` 1"
  case rejected of
    Left CellUnsupportedLocalFixity {} -> pure ()
    _ -> fail ("ordered program accepted a local fixity absent from future Val evidence: " ++ show rejected)
  plan <- analyzeOrderedCell template source >>= either (fail . renderCellSplitError) pure
  let segments = cellInferenceSegments plan
      kinds = map (map (sbKind . cellAnalysisVerdict) . cellPlanItems) segments
      ordinals = map (map cellAnalysisSourceOrdinal . concatMap cellAnalysisSourceItems . cellPlanItems) segments
  assertEqual "ordered declaration and executable runs" [[KBind], [KDecl], [KBind, KBind], [KDecl], [KExpr]] kinds
  assertEqual "ordered segments retain source ordinals" [[0], [1], [2, 3], [4], [5]] ordinals
  case segments of
    [_, firstDeclaration, _, secondDeclaration, _] -> do
      assertEqual "first declaration owns its generated Generic" ["First"]
        (map genericDeclarationTarget (cellPlanGenericDeclarations firstDeclaration))
      assertEqual "second declaration owns its generated Generic" ["Second"]
        (map genericDeclarationTarget (cellPlanGenericDeclarations secondDeclaration))
      let firstSource = concatMap cellAnalysisSource (cellPlanItems firstDeclaration)
          secondSource = concatMap cellAnalysisSource (cellPlanItems secondDeclaration)
      assertEqual "first declaration excludes later source" False ("Second" `isInfixOf` firstSource)
      assertEqual "second declaration excludes earlier source" False ("First" `isInfixOf` secondSource)
    _ -> fail "unexpected ordered segment count"
  forM_
    [ "answer = (43 :: Int)"
    , "answer :: Int\nanswer = 43"
    , "answer = (43 :: Int)\nother = answer + 1"
    ] $ \declarations -> do
      imported <- analyzeOrderedCell template
        ("import Data.List\n" ++ declarations)
        >>= either (fail . renderCellSplitError) pure
      assertEqual "segmentation preserves each parser-owned source item"
        (concatMap cellAnalysisSourceItems (cellPlanItems imported))
        (concatMap (concatMap cellAnalysisSourceItems . cellPlanItems)
          (cellInferenceSegments imported))
      case map cellPlanItems (cellInferenceSegments imported) of
        [[prologue], [declaration]] -> do
          assertEqual "import prologue retains its own original owner" True
            (cellAnalysisPrologueOnly prologue)
          assertEqual "prologue contains no authored declaration" ""
            (cellAnalysisSource prologue)
          assertEqual "authored declarations retain their own original owner" False
            (cellAnalysisPrologueOnly declaration)
          assertEqual "declaration source is not duplicated across owners" 1
            (length [() | suffix <- tails (cellAnalysisSource declaration)
                        , "answer =" `isPrefixOf` suffix])
        _ -> fail "import prologue and authored declarations share a segment"
  shadowed <- analyzeOrderedCell template
    "data Visible a = FirstVisible a\npure ()\ndata Visible = SecondVisible"
    >>= either (fail . renderCellSplitError) pure
  case cellInferenceSegments shadowed of
    [firstRun, _, secondRun] -> do
      let observed run =
            ( map genericDeclarationTarget (cellPlanGenericDeclarations run)
            , map structuralDisplayTargetApplication (cellPlanStructuralDisplayTargets run) )
      assertEqual "generated instances follow each declaration, including a reused type name"
        [(["Visible"], ["(Visible a)"]), (["Visible"], ["(Visible)"])]
        (map observed [firstRun, secondRun])
      let retry rejection = observed (retryCellInstancePlan [rejection "Visible"] firstRun)
      assertEqual "an authored Generic supports this declaration's Display"
        ([], ["(Visible a)"]) (retry GenericDuplicate)
      assertEqual "an authored Display keeps this declaration's Generic"
        (["Visible"], []) (retry StructuralDisplayCompanionDuplicate)
      assertEqual "an unsupported Generic removes both companions"
        ([], []) (retry UnsupportedGeneric)
    _ -> fail "shadowed declarations lost an inference boundary"
  importedType <- analyzeOrderedCell template "import Data.List\ndata Imported = Imported"
    >>= either (fail . renderCellSplitError) pure
  case cellInferenceSegments importedType of
    [prologue, declaration] -> do
      assertEqual "import prologue has no generated Generic" []
        (map genericDeclarationTarget (cellPlanGenericDeclarations prologue))
      assertEqual "authored type owns its generated Generic" ["Imported"]
        (map genericDeclarationTarget (cellPlanGenericDeclarations declaration))
      assertEqual "import prologue has no generated display" []
        (map structuralDisplayTargetName (cellPlanStructuralDisplayTargets prologue))
      assertEqual "authored type owns its generated display" ["Imported"]
        (map structuralDisplayTargetName (cellPlanStructuralDisplayTargets declaration))
    _ -> fail "import and type declaration share a segment"
  let retainedTemplate = unlines
        [ if line == "module CellCheck where"
            then unlines [line
              , "import qualified GHC.Generics as TidepoolCompilerGeneric"
              , "import qualified Tidepool.Inspection.Display as TidepoolCompilerDisplay"]
            else line
        | line <- lines template ]
  retainedPlan <- analyzeOrderedCell retainedTemplate "data Retained = Retained"
    >>= either (fail . renderCellSplitError) pure
  let imports = map locatedImportSource (prologueImports (cellPlanPrologue retainedPlan))
      displayAlias = cellPlanStructuralDisplayAlias retainedPlan
      declarations = concatMap (concatMap cellAnalysisSource . cellPlanItems)
        (cellInferenceSegments retainedPlan)
  [genericAlias] <- pure
    [alias | imported <- imports
      , ["import", "qualified", "GHC.Generics", "as", alias] <- [words imported]]
  assertEqual "generated Generic alias avoids retained template imports" True
    (genericAlias /= "TidepoolCompilerGeneric")
  assertEqual "generated Generic uses its selected import alias" True
    ((genericAlias ++ ".Generic") `isInfixOf` declarations)
  assertEqual "generated Display alias avoids retained template imports" True
    (displayAlias /= "TidepoolCompilerDisplay")
  assertEqual "generated Display imports its selected alias" True
    (("import qualified Tidepool.Inspection.Display as " ++ displayAlias) `elem` imports)
  assertEqual "generated Display uses its selected import alias" True
    ((displayAlias ++ ".Display") `isInfixOf` declarations)
  where
    source = unlines
      [ "first <- pure (0 :: Int)"
      , "data First = First"
      , "middle <- pure first"
      , "middleAgain <- pure middle"
      , "data Second = Second"
      , "middleAgain"
      ]
    template = unlines
      [ "{-# LANGUAGE DeriveGeneric, StandaloneDeriving, FlexibleContexts, FlexibleInstances, UndecidableInstances #-}"
      , "{{CELL_PRAGMAS}}"
      , "module CellCheck where"
      , "{{CELL_IMPORTS}}"
      , "{{CELL_DECLS}}"
      , "__tidepool_cell_check = do { {{CELL_BODY}} } :: Maybe ()"
      ]

checkingSourceRequestRoundTrip :: IO ()
checkingSourceRequestRoundTrip = do
  let fields = [Input "Complete.hs", CheckSource, Include "source-graph"
               , ModuleCandidates "candidates.cbor", BuildProductsDir "interfaces"]
  [flag, payload] <- pure (workerArgv fields)
  case workerRequestFromArgv (workerArgv fields) of
    Right (Just request) -> do
      assertEqual "checking mode retained" True (requestCheckSource request)
      assertEqual "complete input retained" ["Complete.hs"] (requestFiles request)
      assertEqual "candidate manifest retained" (Just "candidates.cbor") (requestModuleCandidates request)
      assertEqual "no product output" Nothing (requestOutDir request)
      assertEqual "no cell planning" False (requestCellPlan request)
    other -> fail ("checking source request round trip failed: " ++ show other)
  -- A resident lane owns only the transport fields from its own frame.
  -- Decode the real worker bytes for the same recipe in two directories.
  let toBytes [] = []
      toBytes (x:y:rest) = fromIntegral (16 * digitToInt x + digitToInt y) : toBytes rest
      toBytes _ = error "odd-length worker fixture"
      frame request = BS.pack (toBytes (last (workerArgv request)))
  forM_ ["/first","/second"] $ \cwd -> do
    request <- either fail pure (workerRequestFromBytes cwd (frame (fields ++ [Include "/shared"])))
    assertEqual "input resolved against frame" [cwd </> "Complete.hs"] (requestFiles request)
    assertEqual "absolute path unchanged" [cwd </> "source-graph","/shared"] (requestIncludes request)
    assertEqual "manifest resolved once" (Just (cwd </> "candidates.cbor")) (requestModuleCandidates request)
    missing <- either fail pure (workerRequestFromBytes cwd (frame [Input "",CheckSource]))
    case admitWorkerRequest missing of
      Left (MissingRequestField _) -> pure ()
      other -> fail ("directory supplied a missing input: " ++ show other)
  case workerRequestFromBytes "relative" (frame fields) of
    Left _ -> pure ()
    Right _ -> fail "accepted relative process directory on a resident lane"
  case workerRequestFromArgv ["--worker-request-v35", payload] of
    Left _ -> pure ()
    other -> fail ("retired request protocol accepted: " ++ show other)
  let retiredPayload = take 14 payload ++ "35" ++ drop 16 payload
  case workerRequestFromArgv [flag, retiredPayload] of
    Left _ -> pure ()
    other -> fail ("retired request bytes accepted: " ++ show other)

  [singleFlag, singlePayload] <- pure (workerArgv [ActivationPreview])
  forM_ ["07", "22", "2d", "3b"] $ \retiredTag -> do
    let retiredField = take (length singlePayload - 2) singlePayload ++ retiredTag
    case workerRequestFromArgv [singleFlag, retiredField] of
      Left message | "retired field tag" `isInfixOf` message -> pure ()
      other -> fail ("retired worker field accepted: " ++ show other)

  let planning = [Input "Cell.hs", CellPlan, CellTemplate "template", CellOut "cell-out"]
  [planningFlag, planningPayload] <- pure (workerArgv planning)
  assertEqual "cell planning retains the current launcher protocol" "--worker-request-v36" planningFlag
  assertEqual "cell plan 51 and template/output 32/33 retain their wire grammar"
    "545052455130333600010000000100000004000000010700000043656c6c2e687333200800000074656d706c617465210800000063656c6c2d6f7574"
    planningPayload
  case workerRequestFromArgv [planningFlag,planningPayload] of
    Right (Just request) -> do
      assertEqual "cell planning mode survives decoding" True (requestCellPlan request)
      assertEqual "cell planning template survives decoding" (Just "template") (requestCellTemplate request)
      assertEqual "cell planning output survives decoding" (Just "cell-out") (requestCellOut request)
      assertEqual "cell planning admits its supported operation" (Right CellPlanOperation)
        (requestOperation <$> admitWorkerRequest request)
    other -> fail ("current cell planning request refused: " ++ show other)
  case workerRequestFromArgv [planningFlag,"5450524551303336000100000001000000010000001f"] of
    Left message | "retired field tag 31" `isInfixOf` message -> pure ()
    other -> fail ("retired finite cell field 31 was not explicitly refused: " ++ show other)

  let world = replicate 64 'a'
      realization = replicate 64 '1' ++ ".7"
      resident = ExactInputsRequest world (ResidentExactInputs realization)
      exactFields = [EnsureExactInputs resident]
  [exactFlag, exactPayload] <- pure (workerArgv exactFields)
  assertEqual "source-free launcher flag matches the independent Rust grammar" "--worker-request-v36" exactFlag
  assertEqual "source-free request matches independent Rust fixture"
    "5450524551303336000100000001000000010000003940000000616161616161616161616161616161616161616161616161616161616161616161616161616161616161616161616161616161616161616161616161616161610042000000313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131312e37" exactPayload
  forM_ [resident
    , ExactInputsRequest world (ResidentExactInputs (replicate 64 'a' ++ ".0"))
    , ExactInputsRequest world (ResidentExactInputs (replicate 64 'a' ++ ".18446744073709551615"))
    , ExactInputsRequest world (CompleteExactInputs "/scope.cbor")
    , ExactInputsRequest world (SuccessorExactInputs (replicate 64 'b') realization "/successor.cbor")] $ \inputs ->
    case workerRequestFromArgv (workerArgv [EnsureExactInputs inputs]) of
      Right (Just request) -> do
        assertEqual "exact acquisition is its own operation" (Right (EnsureExactInputsOperation inputs))
          (requestOperation <$> admitWorkerRequest request)
        assertEqual "exact acquisition has no source" [] (requestFiles request)
        assertEqual "exact acquisition cannot acquire an output" Nothing (requestOutDir request)
        assertEqual "projected source authority is refused" (Left InvalidExactInputsShape)
          (requestOperation <$> admitWorkerRequest request { requestFiles = ["missing.hs"] })
      other -> fail ("source-free exact inputs rejected: " ++ show other)
  forM_ [Input "missing.hs", OutputDir "missing", Include "missing", SessionArtifacts "missing"
        , ModuleCandidates "missing", HarnessProfile, Turn, PortableOutput, EnsureExactInputs resident] $ \extra ->
    forM_ [exactFields ++ [extra], extra : exactFields] $ \mixed ->
      case workerRequestFromArgv (workerArgv mixed) of
        Left _ -> pure ()
        other -> fail ("mixed source-free request accepted: " ++ show other)
  forM_ [ExactInputsRequest "" (ResidentExactInputs realization)
        , ExactInputsRequest "root\0other" (ResidentExactInputs realization)
        , ExactInputsRequest world (ResidentExactInputs "")
        , ExactInputsRequest world (CompleteExactInputs "")
        , ExactInputsRequest world (SuccessorExactInputs "bad-root" realization "/successor.cbor")
        , ExactInputsRequest world (SuccessorExactInputs (replicate 64 'b') "" "/successor.cbor")
        , ExactInputsRequest world (SuccessorExactInputs (replicate 64 'b') realization "")] $ \invalid ->
    case workerRequestFromArgv (workerArgv [EnsureExactInputs invalid]) of
      Left _ -> pure ()
      other -> fail ("invalid opaque transport reference accepted: " ++ show other)
  forM_ [0 .. length exactPayload - 1] $ \end ->
    case workerRequestFromArgv [exactFlag, take end exactPayload] of
      Left _ -> pure ()
      other -> fail ("truncated exact inputs accepted: " ++ show other)
  let framedWorld = "\64\0\0\0" <> BS.replicate 64 97
      framedReference = "\66\0\0\0" <> BS.replicate 64 49 <> ".7"
      outcomeCases =
        [ (ExactInputsReady world realization WorldRetainedAtAdmission,
            "TPEXO004\0" <> framedWorld <> framedReference <> "\0")
        , (ExactInputsReady world realization (WorldActiveOnly (WorldStorageAllowanceExceeded 129 128)),
            "TPEXO004\0" <> framedWorld <> framedReference <> "\1\129\0\0\0\0\0\0\0\128\0\0\0\0\0\0\0")
        , (ExactInputsNeedsAcquisition world WorldNotResidentOnThisWorker, "TPEXO004\1" <> framedWorld <> "\0")
        , (ExactInputsNeedsAcquisition world WorldDifferentWorker, "TPEXO004\1" <> framedWorld <> "\1")
        , (ExactInputsRejected UnsupportedOperation, "TPEXO004\2\0")
        , (ExactInputsRejected InvalidRealization, "TPEXO004\2\1")
        , (ExactInputsRejected InvalidRoot, "TPEXO004\2\2")
        , (ExactInputsRejected AcquisitionRejected, "TPEXO004\2\3") ]
  forM_ outcomeCases $ \(outcome, bytes) ->
    assertEqual "source-free result matches closed independent Rust fixture" (Just bytes)
      (encodeEnsureExactInputsOutcomeWithin (toInteger (BS.length bytes)) outcome)
  forM_ outcomeCases $ \(outcome, bytes) ->
    forM_ [0 .. toInteger (BS.length bytes) - 1] $ \budget ->
      assertEqual "source-free result charges its complete envelope" Nothing
        (encodeEnsureExactInputsOutcomeWithin budget outcome)
  forM_ [ "", "realized", "λ", realization ++ "\0other"
        , replicate 64 'A' ++ ".7", replicate 64 '1' ++ ".00", replicate 64 '1' ++ ".07"
        , replicate 64 '1' ++ ".+7", replicate 64 '1' ++ ".-7"
        , replicate 64 '1' ++ ".18446744073709551616" ] $ \invalid -> do
    case workerRequestFromArgv (workerArgv [EnsureExactInputs (ExactInputsRequest world (ResidentExactInputs invalid))]) of
      Left _ -> pure ()
      other -> fail ("noncanonical realization reference accepted: " ++ show other)
    assertEqual "source-free outcomes reject noncanonical realization references" Nothing
      (encodeEnsureExactInputsOutcomeWithin 1024 (ExactInputsReady world invalid WorldRetainedAtAdmission))
  assertEqual "invalid infinite reference is refused without forcing its complete construction" Nothing
    (encodeEnsureExactInputsOutcomeWithin 1024 (ExactInputsReady world
      (replicate 64 '1' ++ "." ++ repeat '7') WorldRetainedAtAdmission))
  assertEqual "reference grammar inspects at most one character beyond its maximum length" Nothing
    (encodeEnsureExactInputsOutcomeWithin 1024 (ExactInputsReady world
      (realization ++ replicate 20 '0' ++ error "reference grammar forced beyond its bound") WorldRetainedAtAdmission))
  assertEqual "source-free outcomes reject invalid world identity" Nothing
    (encodeEnsureExactInputsOutcomeWithin 1024 (ExactInputsNeedsAcquisition "root\0other" WorldNotResidentOnThisWorker))
  let publicInspection = StructuredInspection (StructuredPublicModule "Data.List") StructuredValueName "map"
        (InspectionProvenance 1 "display-only")
      query = WorldQueryRequest world realization (WorldPublicModuleQuery (WorldPublicInfo publicInspection)) "answer.bin"
  [_, queryPayload] <- pure (workerArgv [WorldQuery query])
  assertEqual "world public query matches the frozen field 58 byte layout"
    "5450524551303336000100000001000000010000003a400000006161616161616161616161616161616161616161616161616161616161616161616161616161616161616161616161616161616161616161616161616161616142000000313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131312e37000109000000446174612e4c69737401030000006d617001000000000000000c000000646973706c61792d6f6e6c790a000000616e737765722e62696e" queryPayload
  forM_ [WorldPublicInfo, WorldPublicType] $ \constructor -> do
    let selected = query { worldQueryQuestion = WorldPublicModuleQuery (constructor publicInspection) }
    case workerRequestFromArgv (workerArgv [WorldQuery selected]) of
      Right (Just request) -> assertEqual "held-world query is one fresh exclusive operation"
        (Right (WorldQueryOperation selected)) (requestOperation <$> admitWorkerRequest request)
      other -> fail ("world query rejected: " ++ show other)
  let pin = InspectionProvenance 1 "display-only"
      current = StructuredInspection StructuredCurrentScope StructuredValueName "map" pin
  forM_ [WorldObservationInfo current,WorldObservationType current
        ,WorldObservationRowFit current "GHC.Base",WorldObservationExpression pin "map"
        ,WorldObservationTypeSearch pin "[a] -> [a]" 16] $ \operand -> do
    let selected = query { worldQueryQuestion = WorldScopedQuery operand }
    case workerRequestFromArgv (workerArgv [WorldQuery selected]) of
      Right (Just request) -> assertEqual "closed scoped operand roundtrips through the same exclusive operation"
        (Right (WorldQueryOperation selected)) (requestOperation <$> admitWorkerRequest request)
      other -> fail ("scoped world query rejected: " ++ show other)
  forM_ [ Input "missing.hs", Include "ambient", InspectOut "other", EnsureExactInputs resident
        , WorldQuery query ] $ \extra ->
    forM_ [[WorldQuery query,extra],[extra,WorldQuery query]] $ \fields ->
      case workerRequestFromArgv (workerArgv fields) of
        Left _ -> pure ()
        other -> fail ("mixed or duplicate held-world query accepted: " ++ show other)
  forM_ [ query { worldQueryIdentity = "caller-label" }
        , query { worldQueryQuestion = WorldPublicModuleQuery (WorldPublicInfo (publicInspection { structuredScope = StructuredCurrentScope })) }
        , query { worldQueryRealization = "" }, query { worldQueryOutput = "" } ] $ \invalid ->
      case workerRequestFromArgv (workerArgv [WorldQuery invalid]) of
        Left _ -> pure ()
        other -> fail ("invalid world query accepted: " ++ show other)

  let cellRecipe = WorldCellRecipe "x <- pure 1" "{{CELL_IMPORTS}}\n{{CELL_BODY}}"
      syntax = WorldCellSyntax ["import Z ()","import qualified A as Q"] (Just "Lib7")
      cellPlan = WorldCellPlanRequest (BS.replicate 32 170) syntax cellRecipe Nothing "plan.cbor"
      cellPrepare = WorldCellPrepareRequest world realization cellRecipe Nothing "plan-receipt" (BS.replicate 32 98) 19
        [(0,PlannedBind 7),(1,PlannedExpression)] "operation" "prepared.cbor" [(BS.replicate 32 42,65537),(BS.replicate 32 127,4097)]
        [(BS.replicate 32 135,1617)]
      cases = [(WorldCellPlan cellPlan,WorldCellPlanOperation cellPlan,"54505245513033360001000000010000000100000040aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa020000000b000000696d706f7274205a20282917000000696d706f7274207175616c69666965642041206173205101040000004c6962370b00000078203c2d20707572652031001e0000007b7b43454c4c5f494d504f5254537d7d0a7b7b43454c4c5f424f44597d7d0009000000706c616e2e63626f72")
              ,(WorldCellPrepare cellPrepare,WorldCellPrepareOperation cellPrepare,"5450524551303336000100000001000000010000003c400000006161616161616161616161616161616161616161616161616161616161616161616161616161616161616161616161616161616161616161616161616161616142000000313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131312e370b00000078203c2d20707572652031001e0000007b7b43454c4c5f494d504f5254537d7d0a7b7b43454c4c5f424f44597d7d000c000000706c616e2d7265636569707462626262626262626262626262626262626262626262626262626262626262621300000000000000020000000000000000000000020700000000000000010000000000000003090000006f7065726174696f6e0d00000070726570617265642e63626f72020000002a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a01000100000000007f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f01100000000000000100000087878787878787878787878787878787878787878787878787878787878787875106000000000000")]
  let operand = Just (WorldCellOperandRequest "private-input.cbor" (BS.replicate 32 7) (BS.replicate 32 8))
  forM_ [WorldCellPlan cellPlan {worldCellPlanOperand=Just (BS.replicate 32 8)}
    ,WorldCellPrepare cellPrepare {worldCellPrepareOperand=operand}] $ \field -> do
      case workerRequestFromArgv (workerArgv [field]) of
        Right (Just request) -> assertEqual "one sealed private operand roundtrips"
          (case field of WorldCellPlan value -> Right (WorldCellPlanOperation value)
                         WorldCellPrepare value -> Right (WorldCellPrepareOperation value)
                         _ -> error "closed operand fixture") (requestOperation <$> admitWorkerRequest request)
        other -> fail ("private operand framing refused: " ++ show other)
  forM_ cases $ \(field,operation,expected) -> do
    [flag,payload] <- pure (workerArgv [field])
    assertEqual "held cell operation matches independent Rust framing" expected payload
    case workerRequestFromArgv [flag,payload] of
      Right (Just request) -> assertEqual "held cell admits exactly its own operation" (Right operation) (requestOperation <$> admitWorkerRequest request)
      other -> fail ("held cell codec rejected data fixture: " ++ show other)
    forM_ [0 .. length payload - 1] $ \end -> case workerRequestFromArgv [flag,take end payload] of
      Left _ -> pure ()
      _ -> fail "truncated held cell request accepted"
    forM_ [Input "ambient.hs",Include "ambient",WorldCellPlan cellPlan,WorldCellPrepare cellPrepare] $ \extra ->
      forM_ [[field,extra],[extra,field]] $ \mixed -> case workerRequestFromArgv (workerArgv mixed) of
        Left _ -> pure ()
        _ -> fail "mixed held cell request accepted"
  [offerFlag,emptyOffer] <- pure (workerArgv [WorldCellPrepare cellPrepare {worldCellPrepareRowOffer=[],worldCellPrepareFileOffer=[]}])
  forM_ [8,16] $ \remaining ->
    case workerRequestFromArgv [offerFlag,take (length emptyOffer - remaining) emptyOffer ++ "ffffffff"] of
      Left _ -> pure ()
      _ -> fail "declared row or file offer exceeds remaining frame"
  forM_ [cellPlan {worldCellPlanRecipe=cellRecipe {worldCellSource=replicate (1024*1024+1) 'λ'}}
        ,cellPlan {worldCellPlanRecipe=cellRecipe {worldCellTemplate=replicate (1024*1024+1) 'λ'}}
        ,cellPlan {worldCellPlanSyntax=WorldCellSyntax ["import A\nimport B"] Nothing}
        ,cellPlan {worldCellPlanSyntax=WorldCellSyntax [] (Just "")}
        ,cellPlan {worldCellPlanOutput=replicate 65537 'x'}] $ \invalid ->
    case workerRequestFromArgv (workerArgv [WorldCellPlan invalid]) of
      Left _ -> pure ()
      _ -> fail "over-budget or malformed held cell recipe accepted"
  forM_ [cellPrepare {worldCellPrepareSlots=[(0,PlannedBind 7),(0,PlannedExpression)]}
        ,cellPrepare {worldCellPrepareSlots=reverse (worldCellPrepareSlots cellPrepare)}
        ,cellPrepare {worldCellPrepareAdmission=BS.replicate 31 98}
        ,cellPrepare {worldCellPrepareRowOffer=[(BS.replicate 32 1,1),(BS.replicate 32 1,1)]}
        ,cellPrepare {worldCellPrepareRowOffer=[(BS.replicate 32 1,1),(BS.replicate 32 1,2)]}
        ,cellPrepare {worldCellPrepareRowOffer=reverse (worldCellPrepareRowOffer cellPrepare)}
        ,cellPrepare {worldCellPrepareFileOffer=[(BS.replicate 32 1,1),(BS.replicate 32 1,2)]}
        ,cellPrepare {worldCellPrepareFileOffer=[(BS.replicate 32 1,0)]}
        ,cellPrepare {worldCellPrepareFileOffer=[(BS.replicate 32 1,64*1024*1024+1)]}
        ,cellPrepare {worldCellPrepareRowOffer=[(BS.replicate 32 1,0)]}
        ,cellPrepare {worldCellPrepareRowOffer=[(BS.replicate 32 1,64*1024*1024+1)]}] $ \invalid ->
    case workerRequestFromArgv (workerArgv [WorldCellPrepare invalid]) of
      Left _ -> pure ()
      _ -> fail "malformed held cell reservation accepted"

portableOutputRequestValidation :: IO ()
portableOutputRequestValidation = do
  let valid = [Input "Fixture.hs", Targets ["first", "second"], OutputDir "out", PortableOutput]
      admit fields = case workerRequestFromArgv (workerArgv fields) of
        Right (Just request) -> pure (request, (requestOperation <$> admitWorkerRequest request))
        other -> fail ("portable request failed to decode: " ++ show other)
  (decoded, accepted) <- admit valid
  assertEqual "portable intent survives typed transport" True (requestPortableOutput decoded)
  assertEqual "portable source operation" (Right SourceOperation) accepted
  (_, inspectionAccepted) <- admit [Input "Fixture.hs", InspectInfo "value", InspectOut "inspection"]
  assertEqual "inspection positive uses the inspection operation"
    (Right InspectionOperation) inspectionAccepted
  (_, mixedAccepted) <- admit (valid ++ [InspectInfo "value"])
  assertEqual "inspection cannot acquire portable output intent"
    (Left InvalidPortableOutputShape) mixedAccepted
  let retained = RetainedGeneration (SymbolIdentity "main" "Producer" "value" "value" Nothing) 41
  (_, retainedAccepted) <- admit (valid ++ [retained])
  assertEqual "portable output refuses retained-generation projection"
    (Left InvalidPortableOutputShape) retainedAccepted
  forM_ [Turn, CellPlan, CheckSource, Classify, ModuleCandidates "scope"
    , SessionArtifacts "scope", CertifyHomeProducts, InjectVal "Binding"
    , BindGen 1, SessionRoot "session", SessionIncarnation "1"] $ \conflict -> do
    case workerRequestFromArgv (workerArgv (valid ++ [conflict])) of
      Left _ -> pure ()
      Right (Just request) -> case (requestOperation <$> admitWorkerRequest request) of
        Left _ -> pure ()
        Right operation -> fail ("portable request accepted conflicting mode: " ++ show operation)
      other -> fail ("portable conflicting request has no decoded operation: " ++ show other)
  forM_ [[Input "Fixture.hs", Targets ["first"], PortableOutput]
    , [Input "Fixture.hs", OutputDir "out", PortableOutput]
    , [Input "Fixture.hs", Targets [], OutputDir "out", PortableOutput]
    , [Input "Fixture.hs", Target "", OutputDir "out", PortableOutput]
    , [Input "Fixture.hs", Targets [""], OutputDir "out", PortableOutput]
    , [Input "Fixture.hs", Targets ["first", ""], OutputDir "out", PortableOutput]] $ \fields -> do
    (_, refused) <- admit fields
    assertEqual "portable output needs targets and output" (Left InvalidPortableOutputShape) refused

certificationRequestValidation :: IO ()
certificationRequestValidation = do
  let valid = [Input "Probe.hs", Targets ["probe"], Include "lib"
              , SessionRoot "/session", BuildProductsDir "/products"
              , CertifyHomeProducts]
  case workerRequestFromArgv (workerArgv valid) of
    Right (Just request) | requestCertifyHomeProducts request -> pure ()
    other -> fail ("home-product certification request rejected: " ++ show other)
  case workerRequestFromArgv (workerArgv (valid ++ [SessionArtifacts "/scope.cbor"])) of
    Right (Just request) | requestSessionArtifacts request == Just "/scope.cbor" -> pure ()
    other -> fail ("home-product certification rejected explicit exact context: " ++ show other)
  case workerRequestFromArgv (workerArgv (valid ++ [ModuleCandidates "/candidates.cbor"])) of
    Right (Just request) | requestCertifyHomeProducts request
      && requestModuleCandidates request == Just "/candidates.cbor" -> pure ()
    other -> fail ("home-product certification rejected authenticated candidate input: " ++ show other)
  let identity = SymbolIdentity "main" "Producer" "value" "value" Nothing
      retained generation = RetainedGeneration identity generation
      decode fields = case workerRequestFromArgv (workerArgv fields) of
        Right (Just request) -> pure request
        other -> fail ("retained-generation request codec refused: " ++ show other)
  forM_ [0,41,maxBound] $ \generation -> do
    request <- decode (valid ++ [retained generation])
    assertEqual "certification codec keeps exact retained identity and generation"
      (Map.singleton identity generation) (requestRetainedGenerations request)
    admitted <- either (fail . show) pure (admitWorkerRequest request)
    assertEqual "certification remains a source operation" SourceOperation (requestOperation admitted)
    assertEqual "certification admission preserves retained projection input"
      (Map.singleton identity generation) (optionRetainedGenerations (admittedRequestOptions admitted))
    case workerRequestFromArgv (workerArgv (valid ++ [retained generation,InjectVal "Val1"])) of
      Left _ -> pure ()
      other -> fail ("retained generation admitted injected products: " ++ show other)
  let preview = [Input "Probe.hs",Turn,ActivationPreview,TurnOut "preview"]
  previewRequest <- decode preview
  assertEqual "activation-preview positive control" (Right ActivationPreviewOperation)
    (requestOperation <$> admitWorkerRequest previewRequest)
  retainedPreview <- decode (preview ++ [retained 41])
  assertEqual "activation preview refuses retained-generation projection" (Left InvalidActivationPreviewShape)
    (requestOperation <$> admitWorkerRequest retainedPreview)
  forM_ [ CellPlan, Classify, Turn, InspectType "Int", InspectTypeBatch "Batch.hs"
        , DeclarationJoin "join.cbor", BindGen 1, InjectVal "Val1"
        , ActivationPreview
        ] $ \field ->
    case workerRequestFromArgv (workerArgv (valid ++ [field])) of
      Left _ -> pure ()
      other -> fail ("home-product certification accepted incompatible field "
        ++ show field ++ ": " ++ show other)
  forM_ [[CertifyHomeProducts], valid ++ [Input "Other.hs"]] $ \fields ->
    case workerRequestFromArgv (workerArgv fields) of
      Left _ -> pure ()
      other -> fail ("home-product certification accepted ambiguous input: " ++ show other)

requestShapeValidation :: IO ()
requestShapeValidation = do
  let request fields = case workerRequestFromArgv (workerArgv fields) of
        Right (Just decoded) -> pure decoded
        other -> fail ("request shape fixture failed to decode: " ++ show other)
      cases =
        [ ("source check accepts explicit compiler inputs"
          , [Input "Probe.hs", CheckSource, Include "lib", ModuleCandidates "scope", BuildProductsDir "products"]
          , Right ())
        , ("cell plan accepts common compile context"
          , [Input "Cell.hs", CellPlan, CellTemplate "template", CellOut "cell-out", Include "lib", OutputDir "out", SessionRoot "session"]
          , Right ())
        ]
        ++ [("source check rejects " ++ label, [Input "Probe.hs", CheckSource, field], Left InvalidSourceCheckShape)
           | (label, field) <- sourceCheckExcludedFields]
        ++ [("cell plan rejects " ++ label, [Input "Cell.hs", CellPlan, field], Left InvalidCellPlanShape)
           | (label, field) <- cellPlanExcludedFields]
        ++ [ ("source check rejects multiple inputs", [Input "A.hs", Input "B.hs", CheckSource], Left InvalidSourceCheckShape)
           , ("cell plan rejects multiple inputs", [Input "A.hs", Input "B.hs", CellPlan], Left InvalidCellPlanShape)
           , ("source check rejects a conflicting cell plan", [Input "Cell.hs", CheckSource, CellPlan], Left InvalidSourceCheckShape)
           ]
  forM_ cases $ \(label, fields, expected) -> do
    decoded <- request fields
    assertEqual label expected (validateRequestShape decoded)
  where
    sourceCheckExcludedFields =
      [ ("output directory", OutputDir "out"), ("target", Target "Main"), ("target group", Targets ["Main"])
      , ("binding generation", BindGen 1)
      , ("session injection", InjectVal "Val1"), ("session root", SessionRoot "session")
      , ("session incarnation", SessionIncarnation "1"), ("session artifacts", SessionArtifacts "scope")
      , ("turn mode", Turn), ("turn template", TurnTemplate "kind" "template")
      , ("turn output", TurnOut "turn"), ("turn verdict", TurnVerdict "ok")
      , ("classification mode", Classify), ("classification output", ClassifyOut "classify")
      , ("cell plan mode", CellPlan), ("cell template", CellTemplate "template")
      , ("cell output", CellOut "cell"), ("harness profile", HarnessProfile)
      , ("declaration join", DeclarationJoin "join"), ("declaration join output", DeclarationJoinOut "join-out")
      , ("activation preview", ActivationPreview)
      , ("inspection strictness", InspectionStrict)
      , ("inspection output", InspectOut "inspect"), ("type batch", InspectTypeBatch "batch")
      , ("inspection query", InspectType "Int")
      , ("retained generation", RetainedGeneration (SymbolIdentity "main" "M" "value" "x" Nothing) 1)
      ]
    cellPlanExcludedFields =
      [ ("turn mode", Turn), ("classification mode", Classify)
      , ("inspection query", InspectType "Int"), ("session artifacts", SessionArtifacts "scope")
      , ("declaration join", DeclarationJoin "join"), ("candidate authority", ModuleCandidates "scope")
      , ("activation preview", ActivationPreview)
      , ("binding generation", BindGen 1)
      , ("retained generation", RetainedGeneration (SymbolIdentity "main" "M" "value" "x" Nothing) 1)
      ]

requestOperationAdmission :: IO ()
requestOperationAdmission = do
  let admit fields = case workerRequestFromArgv (workerArgv fields) of
        Right (Just request) -> (requestOperation <$> admitWorkerRequest request)
        Left _ -> Left ConflictingRequestOperations
        Right Nothing -> Left ConflictingRequestOperations
      recipes =
        [ ([Targets ["first", "second"]], SourceOperation)
        , ([Turn, TurnOut "turn"], TurnOperation)
        , ([Turn, ActivationPreview, TurnOut "turn"], ActivationPreviewOperation)
        , ([Classify, ClassifyOut "classify"], ClassificationOperation)
        , ([CellPlan, CellTemplate "template", CellOut "cell"], CellPlanOperation)
        , ([CheckSource], SourceCheckOperation)
        , ([InspectType "Int", InspectOut "inspect"], InspectionOperation)
        , ([DeclarationJoin "join", DeclarationJoinOut "receipt"], DeclarationOperation "join" "receipt")
        ]
      context = [Input "Input.hs", Include "lib", BuildProductsDir "products"]
  forM_ recipes $ \(fields, expected) ->
    forM_ [context ++ (if expected == InspectionOperation then [Input "Other.hs"] else []) ++ fields ++ fields, reverse (context ++ fields), fields ++ context] $ \history ->
      assertEqual ("operation history " ++ show history) (Right expected) (admit history)
  -- Every pair of distinct primary recipes conflicts; preview is deliberately
  -- a refinement of Turn, rather than a second operation.
  let primary = filter (\(_, operation) -> operation /= SourceOperation && operation /= ActivationPreviewOperation) recipes
  forM_ (zip [0 :: Int ..] primary) $ \(index, (first, _)) ->
    forM_ (drop (index + 1) primary) $ \(second, _) ->
      forM_ [first ++ second, second ++ first] $ \fields ->
        case admit (context ++ fields) of
          Left _ -> pure ()
          Right operation -> fail ("conflicting request admitted as " ++ show operation)
  forM_ (filter (\(_, operation) -> operation /= TurnOperation) primary) $ \(fields, _) ->
    case admit (context ++ [Turn, ActivationPreview] ++ fields) of
      Left _ -> pure ()
      Right operation -> fail ("preview with another operation admitted as " ++ show operation)
  forM_ [ [Input "source"]
        , [Input "unreadable-fifo", Turn, HarnessProfile]
        , [Input "unreadable-fifo", CellPlan, CellOut "output", HarnessProfile]
        , [Input "unreadable-fifo", Classify, HarnessProfile]
        , [Input "unreadable-fifo", InspectInfo "value", HarnessProfile]
        , [Input "unreadable-fifo", InspectInfo "value", InspectInfo "other", InspectOut "output", HarnessProfile]
        , [Input "unreadable-fifo", Turn, TurnOut "output", CellPlan, HarnessProfile]
        , [Input "source", Input "", Target "value"]
        , [Input "source", TurnOut "orphan-output", HarnessProfile]
        , [Input "source", CellTemplate "orphan-template", HarnessProfile]
        ] $ \fields -> case admit fields of
          Left _ -> pure ()
          Right operation -> fail ("malformed full request admitted as " ++ show operation)
  assertEqual "output-only declaration is refused before source dispatch"
    (Left IncompleteDeclarationOperation) (admit (context ++ [DeclarationJoinOut "receipt"]))
  assertEqual "manifest-only declaration is refused before declaration IO"
    (Left IncompleteDeclarationOperation) (admit (context ++ [DeclarationJoin "join"]))
  forM_ [[DeclarationJoin "join"], [DeclarationJoinOut "receipt"], [ActivationPreview]] $ \fields ->
    case admit (context ++ fields) of
      Left _ -> pure ()
      Right operation -> fail ("incomplete request admitted as " ++ show operation)
  forM_ (filter (\(_, operation) -> case operation of DeclarationOperation{} -> False; _ -> True) recipes) $ \(fields, _) ->
    forM_ [DeclarationJoin "join", DeclarationJoinOut "receipt"] $ \orphan ->
      case admit (context ++ fields ++ [orphan]) of
        Left _ -> pure ()
        Right operation -> fail ("orphan declaration field admitted as " ++ show operation)
  assertEqual "inspection queries share one operation" (Right InspectionOperation)
    (admit (context ++ [Input "Other.hs", InspectType "Int", InspectInfo "Maybe", InspectionStrict, InspectOut "out"]))
  assertEqual "multi-target stable-value source context is ancillary" (Right SourceOperation)
    (admit (context ++ [Targets ["a", "b"], SessionRoot "session", InjectVal "Val1"]))
  assertEqual "cell planning templates and injection are ancillary" (Right CellPlanOperation)
    (admit (context ++ [CellPlan, CellOut "cell", CellTemplate "template", TurnTemplate "expr" "turn-template", InjectVal "Val1"]))

requestFieldOrdering :: IO ()
requestFieldOrdering = do
  let identity = SymbolIdentity "main" "Producer" "value" "value" Nothing
      fields =
        [ Input "first.hs", Targets ["a", "b"], Include "one", InjectVal "Val1"
        , TurnTemplate "first" "one.tpl", InspectType "Int", RetainedGeneration identity 1
        , TurnVerdict "old"
        , Input "second.hs", Targets ["c", "d"], Include "two", InjectVal "Val2"
        , TurnTemplate "second" "two.tpl", InspectInfo "answer"
        , RetainedGeneration identity 2, TurnVerdict "new"
        ]
  case workerRequestFromArgv (workerArgv fields) of
    Right (Just request) -> do
      assertEqual "input order" ["first.hs", "second.hs"] (requestFiles request)
      assertEqual "target groups retain order" ["a", "b", "c", "d"] (requestTargets request)
      assertEqual "include order" ["one", "two"] (requestIncludes request)
      assertEqual "injected value order" ["Val1", "Val2"] (requestInjectVals request)
      assertEqual "template order" [("first", "one.tpl"), ("second", "two.tpl")] (requestTurnTemplates request)
      assertEqual "inspection order" [InspectTypeOf "Int", InspectNameInfo "answer"] (requestInspections request)
      assertEqual "duplicate map key remains last-write-wins" (Just 2)
        (Map.lookup identity (requestRetainedGenerations request))
      assertEqual "duplicate scalar remains last-write-wins" (Just "new")
        (requestTurnVerdict request)
    other -> fail ("ordered request failed to decode: " ++ show other)

multilineLetPlacement :: DynFlags -> IO ()
multilineLetPlacement flags = do
  let template = "{{TURN_STMT}}pure ({{BINDERS}})\n"
      signed = unlines
        [ "let findings :: [Text]"
        , "    findings ="
        , "      [\"ready\"]"
        ]
      expected = unlines
        [ "let { findings :: [Text]"
        , "    ;findings ="
        , "      [\"ready\"]"
        , " }"
        , "pure (findings)"
        ]
  assertEqual "signature and equation retain their separator"
    expected (spliceTemplate template signed "findings")
  assertEqual "RHS continuation is not a new declaration"
    "let { checks =\n      [1, 2]\n }\npure (checks)\n"
    (spliceTemplate template "let checks =\n      [1, 2]\n" "checks")
  assertEqual "explicit-brace let is kept"
    "let { checks = [1, 2] }\npure (checks)\n"
    (spliceTemplate template "let { checks = [1, 2] }" "checks")
  forM_ ["let checks =\n      [1, 2]\n", signed] $ \source ->
    case splitCellWithFlags flags source of
      Right [item] -> assertEqual "valid multiline let stays one bind item"
        KBind (sbKind (classifyWithFlags flags (cellSourceText item)))
      other -> fail ("valid multiline let split unexpectedly: " ++ show other)
  assertEqual "under-indented wave RHS is not a valid binding"
    KExpr (sbKind (classifyWithFlags flags "let checks =\n  [1, 2]\n"))
  assertEqual "under-indented typed wave RHS is not a valid binding"
    KExpr (sbKind (classifyWithFlags flags "let findings :: [Text] =\n  [\"ready\"]\n"))
  let reply indent = intercalate "\n" ["let reply = T.unlines",
        indent ++ "[ \"first\"", indent ++ ", \"second\"", indent ++ "]", "respond reply"]
  forM_ [("", 2), ("{-# LANGUAGE OverloadedStrings #-}\npure ()\n", 4)] $ \(prefix, line) -> do
    result <- analyzeOrderedCellWithFlags flags checkTemplate (prefix ++ reply "  ")
    case result of
      Left rejection -> do
        diagnostics <- splitDiagnostics rejection
        case diagnostics of
          Diag (Just ("<cell>", sl, 3, el, _)) DiagError message : _
            | sl == line && el == line && "parse error" `isInfixOf` message -> pure ()
          _ -> fail ("lost authored layout diagnostic: " ++ show diagnostics)
      Right _ -> fail "under-indented list admitted as a let continuation"
  fixed <- analyzeOrderedCellWithFlags flags checkTemplate (reply "      ")
    >>= either (fail . renderCellSplitError) pure
  assertEqual "indented list stays with the let before respond" [KBind, KExpr]
    (map (sbKind . cellAnalysisVerdict) (cellPlanItems fixed))

splitDiagnostics :: CellSplitError -> IO [Diag]
splitDiagnostics rejection = do
  result <- try (throwCellSplitError rejection :: IO ())
  case result of
    Left exception | Just diagnostics <- sourceFailureDiagnostics exception -> pure diagnostics
    _ -> fail ("expected structured parser diagnostics: " ++ show rejection)

multilineLetCompilation :: IO ()
multilineLetCompilation = bracket temporary removeDirectoryRecursive $ \root -> do
  let includes = ["lib"]
      template name = unlines
        [ "{-# LANGUAGE OverloadedStrings #-}"
        , "module " ++ name ++ " where"
        , "import Data.Text (Text)"
        , "result :: IO Int"
        , "result = do { {{TURN_STMT}}; pure (length {{BINDERS}}) }"
        ]
      cases =
        [ ("LetChecks", "let checks =\n      [1, 2]\n", "checks")
        , ("LetFindings", "let findings :: [Text]\n    findings =\n      [\"ready\"]\n", "findings")
        ]
  withResidentPipelineSelectedRequests includes $ \runRequest ->
    runRequest (pure ()) $ \compiler -> forM_ cases $ \(name, source, binder) -> do
      let path = root </> (name ++ ".hs")
      writeFile path (spliceTemplate (template name) source binder)
      _ <- compiler CheckedEnvironment mempty GeneralCompile Nothing path includes Nothing
      pure ()
  where
    temporary = do
      parent <- getTemporaryDirectory
      (path, handle) <- openTempFile parent "tidepool-multiline-let"
      hClose handle
      removeFile path
      createDirectory path
      pure path

-- A source-name collision must not authorize stale Core or prepared STG.
-- The GHC interpreter is an independent value oracle: it does not consume the
-- Tidepool memo, dependency flags or prepared products being checked here.
quasiQuoteSourceReuseCompilation :: IO ()
quasiQuoteSourceReuseCompilation = bracket temporary removeDirectoryRecursive $ \root -> do
  let fixtures = "test-cell-splitter/fixtures/quasiquote-reuse"
      quoterDirectory = root </> "Tidepool" </> "QQ"
      input = root </> "quote-input"
      target = root </> "ShadowUser.hs"
      history = [37, 91, 37] :: [Integer]
      inspect compiler expected = do
        writeFile input (show expected)
        prepared <- compiler PreparedStg mempty GeneralCompile Nothing target [] Nothing
        actual <- boxedIntProducts "ShadowQuoted" "value" prepared
        assertEqual "fresh source observes the current external input" (expected, expected) actual
        pure actual
  createDirectoryIfMissing True quoterDirectory
  copyFile (fixtures </> "ShadowValidate.hs") (quoterDirectory </> "Validate.hs")
  copyFile (fixtures </> "ShadowUser.hs") target
  quoted <- Text.pack <$> readFile' (fixtures </> "ShadowQuoted.hs")
  writeFile (root </> "ShadowQuoted.hs")
    (Text.unpack (Text.replace "QUOTE_INPUT_PATH" (Text.pack input) quoted))
  warm <- withResidentPipelineSelectedRequests [root] $ \runRequest -> do
    within <- runRequest (pure ()) $ \compiler -> mapM (inspect compiler) history
    -- Closing the transaction discards memo state. Reopening on the same
    -- resident compiler must agree with both the warm history and cold GHC.
    across <- forM history $ \expected -> runRequest (pure ()) $ \compiler -> inspect compiler expected
    assertEqual "transaction restart agrees with warm quotation history" within across
    pure within
  cold <- forM history $ \expected -> do
    writeFile input (show expected)
    prepared <- runPipelineSelected PreparedStg target [root]
    boxedIntProducts "ShadowQuoted" "value" prepared
  assertEqual "fresh compiler sessions agree with warm quotation history" warm cold
  oracle <- forM history $ \expected -> do
    writeFile input (show expected)
    coldQuasiQuoteValue [root] target "ShadowUser"
  assertEqual "quoted Core agrees with independent cold GHC" oracle (map (fromInteger . fst) warm)
  assertEqual "quoted prepared STG agrees with independent cold GHC" oracle (map (fromInteger . snd) warm)
  where
    temporary = do
      parent <- getTemporaryDirectory
      (path, handle) <- openTempFile parent "tidepool-quasiquote-reuse"
      hClose handle
      removeFile path
      createDirectory path
      pure path

-- Use the deployed source resource itself. A local module with its spelling
-- is a separate negative control above, never a stand-in for this provider.
pinnedQuasiQuoteSourceCompilation :: IO ()
pinnedQuasiQuoteSourceCompilation = bracket temporary removeDirectoryRecursive $ \root -> do
  let fixtures = "test-cell-splitter/fixtures/quasiquote-reuse"
      target = root </> "PinnedUser.hs"
      includes = [root, "lib"]
  forM_ ["PinnedQuoted.hs", "PinnedUser.hs"] $ \name ->
    copyFile (fixtures </> name) (root </> name)
  withResidentPipelineSelected includes $ \compiler -> do
    fresh <- compiler PreparedStg mempty GeneralCompile Nothing target [] Nothing
    freshSharing <- compilerProductSharing fresh
    repeated <- compiler PreparedStg mempty GeneralCompile Nothing target [] Nothing
    repeatedSharing <- compilerProductSharing repeated
    assertQuotedSourceUncached "pinned provider, fresh" fresh
    assertQuotedSourceUncached "pinned provider, repeated" repeated
    assertCoreSharing "actual pinned quotation is recompiled" False ["PinnedQuoted"] freshSharing repeatedSharing
    assertStgSharing "actual pinned quotation is prepared afresh" False ["PinnedQuoted"] freshSharing repeatedSharing
    assertSameInterfaceEvidenceAndPreparedShape "stable pinned quotation" fresh repeated
  actual <- coldQuasiQuoteValue includes target "PinnedUser"
  assertEqual "independent GHC executes the real pinned provider" 23 actual
  where
    temporary = do
      parent <- getTemporaryDirectory
      (path, handle) <- openTempFile parent "tidepool-pinned-quasiquote"
      hClose handle
      removeFile path
      createDirectory path
      pure path

assertQuotedSourceUncached :: String -> PreparedPipelineResult -> IO ()
assertQuotedSourceUncached label prepared = do
  let evidence = preparedFreshDependencies prepared
  when (dependencyCacheSafe evidence || dependencySelectionComplete evidence) $
    fail (label ++ " authorized ordinary source reuse")

-- This fixture's exported value must be exactly a boxed integer in both
-- compiler products, not merely contain the expected literal somewhere.
boxedIntProducts :: String -> String -> PreparedPipelineResult -> IO (Integer, Integer)
boxedIntProducts owner occurrence prepared = do
  finalized <- maybe (fail "quoted owner has no finalized Core") pure
    (Map.lookup (mkModuleName owner) (pprFinalizedModules prepared))
  core <- case [value | (binder, rhs) <- Core.flattenBinds (cg_binds (finalizedTidyGuts finalized))
      , getOccString binder == occurrence
      , Core.App (Core.Var constructor) (Core.Lit (LitNumber LitNumInt value)) <- [rhs]
      , constructor == dataConWorkId intDataCon] of
    [value] -> pure value
    _ -> fail "quoted Core value is not one boxed Int literal"
  stg <- case [value | modul <- pprModules prepared, moduleNameString (moduleName (pmModule modul)) == owner
      , (Stg.StgTopLifted binding, _) <- pmBindings modul, (binder, rhs) <- pairs binding
      , getOccString binder == occurrence
      , Stg.StgRhsCon _ constructor _ _ [Stg.StgLitArg (LitNumber LitNumInt value)] _ <- [rhs]
      , constructor == intDataCon] of
    [value] -> pure value
    _ -> fail "quoted prepared value is not one boxed Int literal"
  pure (core, stg)
  where
    pairs (Stg.StgNonRec binder rhs) = [(binder, rhs)]
    pairs (Stg.StgRec bindings) = bindings

coldQuasiQuoteValue :: [FilePath] -> FilePath -> String -> IO Int
coldQuasiQuoteValue includes target owner = do
  libdir <- getLibdir
  runGhc (Just libdir) $ do
    flags <- getSessionDynFlags
    _ <- setSessionDynFlags (gopt_set flags Opt_ForceRecomp)
      { backend = interpreterBackend, ghcLink = LinkInMemory
      , importPaths = includes, packageDBFlags = [PackageDB GlobalPkgDb, ClearPackageDBs] }
    targetSpec <- guessTarget target Nothing Nothing
    setTargets [targetSpec]
    load LoadAllTargets >>= \case
      Failed -> fail "independent GHC quotation compilation failed"
      Succeeded -> pure ()
    imported <- parseImportDecl ("import qualified " ++ owner)
    setContext [IIDecl imported]
    actual <- dynCompileExpr (owner ++ ".result")
    maybe (fail "independent GHC quotation result is not Int") pure (fromDynamic actual)

untrackedCompileTimeCompilation :: IO ()
untrackedCompileTimeCompilation = bracket temporary removeDirectoryRecursive $ \root -> do
  let dependency = root </> "QuasiQuoteDependency.hs"
      templateDependency = root </> "TemplateDependency.hs"
      cppDependency = root </> "CppDependency.hs"
      cppUser = root </> "CppUser.hs"
      externalPreprocessor = root </> "untracked-preprocessor"
      preprocessorInput = root </> "preprocessor-input.txt"
      preprocessedDependency = root </> "PreprocessedDependency.hs"
      preprocessedUser = root </> "PreprocessedUser.hs"
      noQuoteUser = root </> "NoQuoteUser.hs"
      target = root </> "QuasiQuoteTarget.hs"
      -- A local provider may use the same spelling as a shipped provider.
      -- Neither that spelling nor an import/reexport shape proves purity.
      qqDir = root </> "Tidepool" </> "QQ"
      qqLabel = qqDir </> "Label.hs"
      -- Compile through consumers so these modules own dependency products.
      labelDependency = root </> "LabelDependency.hs"
      labelUser = root </> "LabelUser.hs"
      localQuoter = root </> "LocalQuoteQuoter.hs"
      localQuoteDependency = root </> "LocalQuoteDependency.hs"
      localQuoteUser = root </> "LocalQuoteUser.hs"
  writeFile dependency $ unlines
    [ "{-# LANGUAGE QuasiQuotes #-}"
    , "module QuasiQuoteDependency (value) where"
    , "value :: Int"
    , "value = 42"
    ]
  writeFile templateDependency $ unlines
    [ "{-# LANGUAGE TemplateHaskell #-}"
    , "module TemplateDependency (other) where"
    , "other :: Int"
    , "other = 1"
    ]
  writeFile noQuoteUser $ unlines
    [ "{-# LANGUAGE QuasiQuotes #-}"
    , "module NoQuoteUser where"
    , "import QuasiQuoteDependency (value)"
    , "result = value"
    ]
  writeFile cppDependency $ unlines
    [ "{-# LANGUAGE CPP #-}"
    , "module CppDependency where"
    , "value = (42 :: Int)"
    ]
  writeFile cppUser $ unlines
    [ "module CppUser where"
    , "import CppDependency (value)"
    , "result = value"
    ]
  writeFile preprocessorInput "outside the Haskell source graph"
  writeFile externalPreprocessor $ unlines
    [ "#!/usr/bin/env sh"
    , "cat " ++ show preprocessorInput ++ " >/dev/null"
    , "cat \"$2\" >\"$3\""
    ]
  preprocessorPermissions <- getPermissions externalPreprocessor
  setPermissions externalPreprocessor (setOwnerExecutable True preprocessorPermissions)
  writeFile preprocessedDependency $ unlines
    [ "{-# OPTIONS_GHC -F -pgmF " ++ show externalPreprocessor ++ " #-}"
    , "module PreprocessedDependency where"
    , "value = (42 :: Int)"
    ]
  writeFile preprocessedUser $ unlines
    [ "module PreprocessedUser where"
    , "import PreprocessedDependency (value)"
    , "result = value"
    ]
  writeFile target $ unlines
    [ "module QuasiQuoteTarget where"
    , "import QuasiQuoteDependency (value)"
    , "import TemplateDependency (other)"
    , "result = value + other"
    ]
  createDirectoryIfMissing True qqDir
  writeFile qqLabel $ unlines
    [ "module Tidepool.QQ.Label (label) where"
    , "import Language.Haskell.TH (litE, stringL)"
    , "import Language.Haskell.TH.Quote (QuasiQuoter(..))"
    , "label :: QuasiQuoter"
    , "label = QuasiQuoter"
    , "  { quoteExp = \\source -> litE (stringL source)"
    , "  , quotePat = \\_ -> fail \"label is expression-only\""
    , "  , quoteType = \\_ -> fail \"label is expression-only\""
    , "  , quoteDec = \\_ -> fail \"label is expression-only\""
    , "  }"
    ]
  writeFile labelDependency $ unlines
    [ "{-# LANGUAGE QuasiQuotes #-}"
    , "module LabelDependency (value) where"
    , "import Tidepool.QQ.Label (label)"
    , "value :: String"
    , "value = [label|orbit-motif|]"
    ]
  writeFile labelUser $ unlines
    [ "module LabelUser where"
    , "import LabelDependency (value)"
    , "result = value"
    ]
  writeFile localQuoter $ unlines
    [ "module LocalQuoteQuoter (myqq) where"
    , "import Language.Haskell.TH (litE, stringL)"
    , "import Language.Haskell.TH.Quote (QuasiQuoter(..))"
    , "myqq :: QuasiQuoter"
    , "myqq = QuasiQuoter"
    , "  { quoteExp = \\source -> litE (stringL source)"
    , "  , quotePat = \\_ -> fail \"myqq is expression-only\""
    , "  , quoteType = \\_ -> fail \"myqq is expression-only\""
    , "  , quoteDec = \\_ -> fail \"myqq is expression-only\""
    , "  }"
    ]
  writeFile localQuoteDependency $ unlines
    [ "{-# LANGUAGE QuasiQuotes #-}"
    , "module LocalQuoteDependency (value) where"
    , "import LocalQuoteQuoter (myqq)"
    , "value :: String"
    , "value = [myqq|hello|]"
    ]
  writeFile localQuoteUser $ unlines
    [ "module LocalQuoteUser where"
    , "import LocalQuoteDependency (value)"
    , "result = value"
    ]
  -- Open imports and reexports carry the same conservative quotation fact.
  let decoyModule = root </> "Decoy.hs"
      openImportDependency = root </> "OpenImportDependency.hs"
      openImportUser = root </> "OpenImportUser.hs"
      reexportModule = root </> "LabelReexport.hs"
      reexportDependency = root </> "ReexportDependency.hs"
      reexportUser = root </> "ReexportUser.hs"
  writeFile decoyModule $ unlines
    [ "module Decoy (decoy) where"
    , "decoy :: Int"
    , "decoy = 0"
    ]
  writeFile openImportDependency $ unlines
    [ "{-# LANGUAGE QuasiQuotes #-}"
    , "module OpenImportDependency (value) where"
    , "import Tidepool.QQ.Label"
    , "import Decoy"
    , "value :: String"
    , "value = [label|orbit-motif|]"
    ]
  writeFile openImportUser $ unlines
    [ "module OpenImportUser where"
    , "import OpenImportDependency (value)"
    , "result = value"
    ]
  writeFile reexportModule $ unlines
    [ "module LabelReexport (label) where"
    , "import Tidepool.QQ.Label (label)"
    ]
  writeFile reexportDependency $ unlines
    [ "{-# LANGUAGE QuasiQuotes #-}"
    , "module ReexportDependency (value) where"
    , "import LabelReexport (label)"
    , "value :: String"
    , "value = [label|orbit-motif|]"
    ]
  writeFile reexportUser $ unlines
    [ "module ReexportUser where"
    , "import ReexportDependency (value)"
    , "result = value"
    ]
  direct <- runPipelineSelected PreparedStg target [root]
  let evidence = preparedFreshDependencies direct
  when (dependencyCacheSafe evidence || dependencySelectionComplete evidence) $
    fail "TemplateHaskell source produced complete dependency evidence"
  noQuotes <- runPipelineSelected PreparedStg noQuoteUser [root]
  assertComplete "QuasiQuotes enabled without occurrences" noQuotes
  cpp <- runPipelineSelected PreparedStg cppUser [root]
  assertIncomplete "CPP enabled" cpp
  preprocessed <- runPipelineSelected PreparedStg preprocessedUser [root]
  assertIncomplete "external preprocessor with an untracked input" preprocessed
  withResidentPipelineSelected [root] $ \compile -> do
    cold <- compile PreparedStg mempty GeneralCompile Nothing target [] Nothing
    coldSharing <- compilerProductSharing cold
    warm <- compile PreparedStg mempty GeneralCompile Nothing target [] Nothing
    warmSharing <- compilerProductSharing warm
    assertIncomplete "TemplateHaskell source, repeated" warm
    assertSameInterfaceEvidenceAndPreparedShape "conservative compile-time gate preserves native output" cold warm
    assertCoreSharing "unused QuasiQuotes extension retains its tracked owner" True
      ["QuasiQuoteDependency"] coldSharing warmSharing
    assertCoreSharing "TemplateHaskell source is finalized afresh" False
      ["TemplateDependency"] coldSharing warmSharing
    preprocessedCold <- compile PreparedStg mempty GeneralCompile Nothing preprocessedUser [] Nothing
    preprocessedColdSharing <- compilerProductSharing preprocessedCold
    assertIncomplete "external preprocessor, fresh" preprocessedCold
    writeFile preprocessorInput "changed outside the Haskell source graph"
    preprocessedWarm <- compile PreparedStg mempty GeneralCompile Nothing preprocessedUser [] Nothing
    preprocessedWarmSharing <- compilerProductSharing preprocessedWarm
    assertIncomplete "external preprocessor, repeated" preprocessedWarm
    assertSameInterfaceEvidenceAndPreparedShape "untracked external input with unchanged output" preprocessedCold preprocessedWarm
    assertCoreSharing "untracked preprocessor input prevents native owner reuse" False
      ["PreprocessedDependency"] preprocessedColdSharing preprocessedWarmSharing
    let quotedSource label owner user = do
          fresh <- compile PreparedStg mempty GeneralCompile Nothing user [] Nothing
          freshSharing <- compilerProductSharing fresh
          assertIncomplete (label ++ ", fresh") fresh
          repeated <- compile PreparedStg mempty GeneralCompile Nothing user [] Nothing
          repeatedSharing <- compilerProductSharing repeated
          assertIncomplete (label ++ ", repeated") repeated
          assertSameInterfaceEvidenceAndPreparedShape (label ++ " preserves output") fresh repeated
          assertCoreSharing (label ++ " recompiles canonical owner") False [owner] freshSharing repeatedSharing
          assertStgSharing (label ++ " prepares a fresh body") False [owner] freshSharing repeatedSharing
    quotedSource "local same-name pure quasiquote" "LabelDependency" labelUser
    quotedSource "local same-name pure quasiquote via open import" "OpenImportDependency" openImportUser
    quotedSource "local same-name pure quasiquote via reexport" "ReexportDependency" reexportUser
    localCold <- compile PreparedStg mempty GeneralCompile Nothing localQuoteUser [] Nothing
    localColdSharing <- compilerProductSharing localCold
    assertIncomplete "local quasiquote, fresh" localCold
    localWarm <- compile PreparedStg mempty GeneralCompile Nothing localQuoteUser [] Nothing
    localWarmSharing <- compilerProductSharing localWarm
    assertIncomplete "local quasiquote, repeated" localWarm
    assertSameInterfaceEvidenceAndPreparedShape "local quasiquote preserves native output" localCold localWarm
    assertCoreSharing "local quasiquoter prevents owner reuse" False
      ["LocalQuoteDependency"] localColdSharing localWarmSharing
    let dependent = root </> "quote-input.txt"
    writeFile dependent "tracked input"
    -- Use a fresh quoter identity: reusing an already linked TH provider
    -- would observe its old bytecode rather than this fixture's implementation.
    writeFile (qqDir </> "Validate.hs") $ unlines
      [ "module Tidepool.QQ.Validate (uri) where"
      , "import Language.Haskell.TH (litE, stringL)"
      , "import Language.Haskell.TH.Syntax (addDependentFile)"
      , "import Language.Haskell.TH.Quote (QuasiQuoter(..))"
      , "uri :: QuasiQuoter"
      , "uri = QuasiQuoter"
      , "  { quoteExp = \\source -> addDependentFile " ++ show dependent ++ " >> litE (stringL source)"
      , "  , quotePat = \\_ -> fail \"label is expression-only\""
      , "  , quoteType = \\_ -> fail \"label is expression-only\""
      , "  , quoteDec = \\_ -> fail \"label is expression-only\""
      , "  }"
      ]
    let dependentQuote = root </> "DependentQuote.hs"
        dependentUser = root </> "DependentUser.hs"
    writeFile dependentQuote $ unlines
      [ "{-# LANGUAGE QuasiQuotes #-}"
      , "module DependentQuote where"
      , "import Tidepool.QQ.Validate (uri)"
      , "value :: String"
      , "value = [uri|tracked|]"
      ]
    writeFile dependentUser $ unlines
      [ "module DependentUser where"
      , "import DependentQuote (value)"
      , "result :: String"
      , "result = value"
      ]
    originalDependentBytes <- BS.readFile dependent
    withDependentFile <- compile PreparedStg mempty GeneralCompile Nothing dependentUser [] Nothing
    assertIncomplete "local same-name provider with a dependent file" withDependentFile
    dependentSharing <- compilerProductSharing withDependentFile
    writeFile dependent "changed tracked input"
    changedDependentBytes <- BS.readFile dependent
    dependentWarm <- compile PreparedStg mempty GeneralCompile Nothing dependentUser [] Nothing
    dependentWarmSharing <- compilerProductSharing dependentWarm
    assertIncomplete "local same-name provider with a changed dependent file" dependentWarm
    assertSamePreparedAbiAndShape "dependent-file recheck preserves ABI and typed output"
      withDependentFile dependentWarm
    let quoteInterface prepared = maybe (fail "dependent-file quoter lost its finalized interface")
          (pure . hm_iface . finalizedHomeModInfo)
          (Map.lookup (mkModuleName "DependentQuote") (pprFinalizedModules prepared))
        dependentFingerprint interface = case
            [usg_file_hash usage | usage@UsageFile{} <- mi_usages interface
              , unpackFS (usg_file_path usage) == dependent] of
          [fingerprint] -> pure fingerprint
          _ -> fail "dependent-file quoter lost its unique actual file usage"
    originalInterface <- quoteInterface withDependentFile
    changedInterface <- quoteInterface dependentWarm
    originalFingerprint <- dependentFingerprint originalInterface
    changedFingerprint <- dependentFingerprint changedInterface
    assertEqual "original dependent-file usage seals the actual file bytes"
      (fingerprintByteString originalDependentBytes) originalFingerprint
    assertEqual "rechecked dependent-file usage seals the changed file bytes"
      (fingerprintByteString changedDependentBytes) changedFingerprint
    when (originalFingerprint == changedFingerprint
        || mi_iface_hash (mi_final_exts originalInterface) == mi_iface_hash (mi_final_exts changedInterface)) $
      fail "changed dependent-file input retained stale usage or full interface evidence"
    assertCoreSharing "addDependentFile prevents reuse" False
      ["DependentQuote"] dependentSharing dependentWarmSharing
    -- Observe the value only after the ordinary consumer's measured cache
    -- checks. This splice cannot make those checks conservative on its own.
    let valueOracle = root </> "DependentValueOracle.hs"
    writeFile valueOracle $ unlines
      [ "{-# LANGUAGE TemplateHaskell #-}"
      , "module DependentValueOracle where"
      , "import DependentQuote (value)"
      , "import Language.Haskell.TH (litE, stringL)"
      , "result :: String"
      , "result = $(if value == \"tracked\" then litE (stringL value)"
      , "  else fail \"dependent-file quoter changed its compiled value\")"
      ]
    void (compile PreparedStg mempty GeneralCompile Nothing valueOracle [] Nothing)
  where
    assertComplete label result = do
      let evidence = preparedFreshDependencies result
      unless (dependencyCacheSafe evidence && dependencySelectionComplete evidence) $
        fail (label ++ " did not produce complete dependency evidence")
    assertIncomplete label result = do
      let evidence = preparedFreshDependencies result
      when (dependencyCacheSafe evidence || dependencySelectionComplete evidence) $
        fail (label ++ " produced complete dependency evidence")
    temporary = do
      parent <- getTemporaryDirectory
      (path, handle) <- openTempFile parent "tidepool-untracked-compile-time"
      hClose handle
      removeFile path
      createDirectory path
      pure path

dependencyEvidenceCompilation :: IO ()
dependencyEvidenceCompilation = bracket temporary removeDirectoryRecursive $ \root -> do
  let home = root </> "WitnessA.hs"
      boot = root </> "WitnessA.hs-boot"
      sibling = root </> "WitnessB.hs"
      types = root </> "WitnessTypes.hs"
      target = root </> "WitnessTarget.hs"
  writeFile types "module WitnessTypes where\ndata T = T\n"
  writeFile boot $ unlines
    [ "module WitnessA where"
    , "import WitnessTypes (T)"
    , "value :: T"
    ]
  writeFile home $ unlines
    [ "module WitnessA where"
    , "import WitnessB (helper)"
    , "import WitnessTypes (T)"
    , "value :: T"
    , "value = helper"
    ]
  writeFile sibling $ unlines
    [ "module WitnessB where"
    , "import {-# SOURCE #-} WitnessA (value)"
    , "helper = value"
    ]
  writeFile target $ unlines
    [ "{-# LANGUAGE PackageImports #-}"
    , "module WitnessTarget where"
    , "import qualified Data.Text as Text"
    , "import qualified \"containers\" Data.Map as Map"
    , "import WitnessA (value)"
    , "result = (Text.length (Text.pack \"x\"), value, Map.size Map.empty)"
    ]
  prepared <- runPipelineSelected PreparedStg target [root]
  let evidence = preparedFreshDependencies prepared
      resolutions = dependencyResolutions evidence
      selectedPaths = [path | resolution <- resolutions
                            , Just path <- [dependencyResolutionSelected resolution]]
      packageWitnesses = [resolution | resolution <- resolutions
        , dependencyResolutionModule resolution == "Data.Text"]
      qualifiedWitnesses = [resolution | resolution <- resolutions
        , dependencyResolutionModule resolution == "Data.Map"]
  unless (preparedExactCompilation prepared == Nothing) $
    fail "ordinary source compile acquired exact-scope evidence"
  forM_ [("WitnessTarget",[("main","WitnessA")]),("WitnessB",[("main","WitnessA")])] $ \(owner,expected) -> do
    requirements <- either fail pure (preparedHomeRequirements prepared "main" owner)
    assertEqual "complete source requirements preserve ordinary and SOURCE edges and exclude packages"
      expected requirements
  unless (any (isSuffixOf "WitnessA.hs-boot") selectedPaths) $
    fail "SOURCE import did not retain its selected boot-interface witness"
  unless (any (isSuffixOf "WitnessA.hs") selectedPaths) $
    fail "ordinary home import did not retain its selected source witness"
  unless (case packageWitnesses of
      [resolution] -> dependencyResolutionSelected resolution == Nothing
        && any (isSuffixOf ("Data" </> "Text.hs"))
          (dependencyResolutionCandidates resolution)
      _ -> False) $
    fail "package import did not retain absent higher-priority home candidates"
  unless ("Data.Text" `elem` dependencyPackages evidence) $
    fail "package import was not recorded in dependency evidence"
  unless (case qualifiedWitnesses of
      [resolution] -> case dependencyResolutionQualifier resolution of
        DependencyOtherUnit _ -> dependencyResolutionSelected resolution == Nothing
          && null (dependencyResolutionCandidates resolution)
        _ -> False
      _ -> False) $
    fail "qualified package import was not distinguished from home lookup"
  previousTiming <- lookupEnv "TIDEPOOL_TIMING"
  setEnv "TIDEPOOL_TIMING" "1"
  (withResidentPipelineSelected [root] $ \compile -> do
    before <- compile PreparedStg mempty GeneralCompile Nothing target [] Nothing
    appendFile boot "\n-- boot-only mutation\n"
    staleBoot <- revalidateDependencyEvidence (preparedFreshDependencies before)
    assertEqual "boot mutation invalidates the prior consumed source witness" False staleBoot
    (changed, changedLog) <- captureStderr root "boot-changed" $
      compile PreparedStg mempty GeneralCompile Nothing target [] Nothing
    assertContains "boot-only mutation invalidates its SOURCE importer"
      "tidepool-memo-miss module=WitnessB" changedLog
    assertConsumedSource "changed boot" boot changed
    appendFile types "\n-- transitive boot dependency mutation\n"
    staleTypes <- revalidateDependencyEvidence (preparedFreshDependencies changed)
    assertEqual "transitive boot dependency invalidates the prior source witness" False staleTypes
    (transitive, transitiveLog) <- captureStderr root "boot-dependency-changed" $
      compile PreparedStg mempty GeneralCompile Nothing target [] Nothing
    assertContains "dependency imported by boot interface invalidates SOURCE importer"
      "tidepool-memo-miss module=WitnessB" transitiveLog
    assertConsumedSource "transitive boot dependency" types transitive)
    `finally` maybe (unsetEnv "TIDEPOOL_TIMING") (setEnv "TIDEPOOL_TIMING") previousTiming
  where
    assertConsumedSource label path result = do
      actual <- shaHex <$> BS.readFile path
      let evidence = preparedFreshDependencies result
          consumed = [dependencySourceSha256 source | source <- dependencySources evidence
            , dependencySourcePath source == path]
      assertEqual (label ++ " records the actual current source bytes") [actual] consumed
      current <- revalidateDependencyEvidence evidence
      assertEqual (label ++ " returns a current dependency selection") True current
      requirements <- either fail pure (preparedHomeRequirements result "main" "WitnessB")
      assertEqual (label ++ " preserves its selected SOURCE owner") [("main","WitnessA")] requirements
    temporary = do
      parent <- getTemporaryDirectory
      (path, handle) <- openTempFile parent "tidepool-dependency-evidence"
      hClose handle
      removeFile path
      createDirectory path
      pure path

-- | Two checkouts resolving byte-identical dependency modules at different
-- absolute paths (a worktree-per-actor checkout against the same workspace)
-- must still hit the memo: the dependency's content is unchanged, only the
-- selected path differs, and a path string cannot change compiled Core.
-- 'Dep'/'Target' live under two sibling roots with identical content;
-- 'Importer' (fixed location, never itself duplicated) imports 'Target'
-- indirectly so 'Target' is never the compile's own evicted entry — only an
-- indirect dependency, matching the parent/child worktree shape.
pathInsensitiveWitnessCompilation :: IO ()
pathInsensitiveWitnessCompilation = bracket temporary removeDirectoryRecursive $ \root -> do
  let workDir = root </> "work"
      rootA = root </> "rootA"
      rootB = root </> "rootB"
      sharedRoot = root </> "shared"
      importer = workDir </> "Importer.hs"
      depContent =
        [ "module Dep where"
        , "value :: Int"
        , "value = 1"
        ]
      targetContent =
        [ "module Target where"
        , "import Dep (value)"
        , "import Shared (shared)"
        , "result :: Int"
        , "result = value + shared"
        ]
  createDirectoryIfMissing True workDir
  createDirectoryIfMissing True rootA
  createDirectoryIfMissing True rootB
  createDirectoryIfMissing True sharedRoot
  writeFile (sharedRoot </> "Shared.hs") "module Shared where\nshared = (1 :: Int)\n"
  writeFile (rootA </> "Dep.hs") (unlines depContent)
  writeFile (rootB </> "Dep.hs") (unlines depContent)
  writeFile (rootA </> "Target.hs") (unlines targetContent)
  writeFile (rootB </> "Target.hs") (unlines targetContent)
  writeFile importer $ unlines
    [ "module Importer where"
    , "import Target (result)"
    , "total :: Int"
    , "total = result + 1"
    ]
  withResidentPipelineSelectedRequests [workDir] $ \runRequest ->
    runRequest (pure ()) $ \compile -> do
      cold <- compile PreparedStg mempty GeneralCompile Nothing importer [rootA, sharedRoot] Nothing
      coldSharing <- compilerProductSharing cold
      warm <- compile PreparedStg mempty GeneralCompile Nothing importer [rootB, sharedRoot] Nothing
      warmSharing <- compilerProductSharing warm
      let evidence = preparedFreshDependencies warm
          obsoletePaths = [path | resolution <- dependencyResolutions evidence
            , path <- dependencyResolutionCandidates resolution, rootA `isPrefixOf` path]
          selectedPaths = [path | resolution <- dependencyResolutions evidence
            , Just path <- [dependencyResolutionSelected resolution]]
      unless (null obsoletePaths) $
        fail ("previous request roots leaked through shared module summary: " ++ show obsoletePaths)
      unless (all (`elem` selectedPaths) [rootB </> "Dep.hs", rootB </> "Target.hs"]) $
        fail "changed import roots did not retain their current source selections"
      unless (dependencyCacheSafe evidence && dependencySelectionComplete evidence) $
        fail "changed import roots lost complete dependency evidence"
      assertSameInterfaceEvidenceAndPreparedShape "path-insensitive source selection preserves output" cold warm
      assertCoreSharing "byte-identical dependencies reuse finalized owners across roots" True
        ["Dep", "Target", "Shared"] coldSharing warmSharing
      assertStgSharing "byte-identical dependencies reuse prepared bodies across roots" True
        ["Dep", "Target", "Shared"] coldSharing warmSharing
      writeFile (rootB </> "Dep.hs") "module Dep where\nvalue :: Int\nvalue = missingValue\n"
      invalid <- try (compile PreparedStg mempty GeneralCompile Nothing importer [rootB, sharedRoot] Nothing)
        :: IO (Either DependencyLoadFailure PreparedPipelineResult)
      case invalid of
        Left (DependencySourceFailure diagnostics) ->
          unless (any (\diagnostic -> dSeverity diagnostic == DiagError
              && "missingValue" `isInfixOf` dMessage diagnostic
              && case dFile diagnostic of
                Just (path, _, _, _, _) -> path == logicalCompilerSourcePath
                  (mkModule (stringToUnit "main") (mkModuleName "Dep")) (rootB </> "Dep.hs")
                Nothing -> False) diagnostics) $
            fail "changed-root dependency error did not identify the current source"
        Left DependencyWorkerFailure -> fail "changed-root dependency error became a worker failure"
        Right _ -> fail "path-insensitive reuse ignored changed source bytes"
  where
    temporary = do
      parent <- getTemporaryDirectory
      (path, handle) <- openTempFile parent "tidepool-path-insensitive-witness"
      hClose handle
      removeFile path
      createDirectory path
      pure path


validationMemoCompilation :: IO ()
validationMemoCompilation = bracket temporary removeDirectoryRecursive $ \root -> do
  let base = root </> "WarmBase.hs"
      reexport = root </> "WarmReexport.hs"
      child = root </> "WarmChild.hs"
      target = root </> "WarmTarget.hs"
      producer = root </> "MemoProducer.hs"
      facade = root </> "MemoFacade.hs"
      consumer = root </> "MemoConsumer.hs"
      memoTarget = root </> "MemoTarget.hs"
      chainLength = 16 :: Int
      chainName index = "WarmChain" ++ show index
  writeFile base "module WarmBase (value) where\nvalue :: Int\nvalue = 42\n"
  writeFile reexport "module WarmReexport (value) where\nimport WarmBase (value)\n"
  writeFile child "module WarmChild (value) where\nimport WarmReexport (value)\n"
  forM_ [1 .. chainLength] $ \index -> do
    let previous = if index == 1 then "WarmChild" else chainName (index - 1)
    writeFile (root </> chainName index ++ ".hs") $ unlines
      [ "module " ++ chainName index ++ " (value) where"
      , "import " ++ previous ++ " (value)"
      ]
  writeFile target $ unlines
    [ "module WarmTarget where"
    , "import " ++ chainName chainLength ++ " (value)"
    , "result = value"
    ]
  writeFile producer "module MemoProducer (value) where\nvalue :: Int\nvalue = 42\n"
  writeFile facade "module MemoFacade (value) where\nimport MemoProducer (value)\n"
  writeFile consumer "module MemoConsumer (result) where\nimport MemoFacade (value)\nresult = value + 1\n"
  writeFile memoTarget "module MemoTarget where\nimport MemoConsumer (result)\nfinal = result\n"
  withResidentPipelineSelected [root] $ \compile -> do
    cold <- compile PreparedStg mempty GeneralCompile Nothing target [] Nothing
    coldSharing <- compilerProductSharing cold
    warm <- compile PreparedStg mempty GeneralCompile Nothing target [] Nothing
    warmSharing <- compilerProductSharing warm
    let allOwners = sort (["WarmBase", "WarmReexport", "WarmChild", "WarmTarget"]
          ++ map chainName [1 .. chainLength])
        validationOwners = ["WarmReexport", "WarmChild"] ++ map chainName [1 .. chainLength]
    assertEqual "chain keeps every canonical interface owner" allOwners
      (sort (map moduleNameString (Map.keys (pprFinalizedModules cold))))
    assertEqual "reexport chain selects only executable owners" ["WarmBase", "WarmTarget"]
      (preparedOwnerNames cold)
    assertSameInterfaceEvidenceAndPreparedShape "validation-only chain preserves prepared target" cold warm
    assertCoreSharing "transaction retains canonical validation-only facts" True validationOwners coldSharing warmSharing
    assertStgSharing "transaction retains reachable dependency body" True ["WarmBase"] coldSharing warmSharing
    assertStgSharing "request target body is prepared afresh" False ["WarmTarget"] coldSharing warmSharing
    executableCold <- compile PreparedStg mempty GeneralCompile Nothing memoTarget [] Nothing
    executableColdSharing <- compilerProductSharing executableCold
    assertEqual "reexport consumer selects its defining executable owner"
      ["MemoConsumer", "MemoProducer", "MemoTarget"] (preparedOwnerNames executableCold)
    executableWarm <- compile PreparedStg mempty GeneralCompile Nothing memoTarget [] Nothing
    executableWarmSharing <- compilerProductSharing executableWarm
    assertSameInterfaceEvidenceAndPreparedShape "complete cached product preserves native output" executableCold executableWarm
    assertCoreSharing "transaction retains executable canonical owners" True
      ["MemoProducer", "MemoFacade", "MemoConsumer"] executableColdSharing executableWarmSharing
    assertStgSharing "transaction retains executable prepared bodies" True
      ["MemoProducer", "MemoConsumer"] executableColdSharing executableWarmSharing
    previousDrop <- lookupEnv "TIDEPOOL_TEST_DROP_MEMO_INTERFACE"
    regenerated <- (do
        setEnv "TIDEPOOL_TEST_DROP_MEMO_INTERFACE" "MemoProducer"
        compile PreparedStg mempty GeneralCompile Nothing memoTarget [] Nothing)
      `finally` maybe (unsetEnv "TIDEPOOL_TEST_DROP_MEMO_INTERFACE")
                      (setEnv "TIDEPOOL_TEST_DROP_MEMO_INTERFACE") previousDrop
    regeneratedSharing <- compilerProductSharing regenerated
    assertSameInterfaceEvidenceAndPreparedShape "interface recovery restores paired prepared output" executableCold regenerated
    assertCoreSharing "missing retained interface regenerates its canonical owner" False
      ["MemoProducer"] executableWarmSharing regeneratedSharing
    assertStgSharing "producer interface loss regenerates producer and dependent bodies" False
      ["MemoProducer", "MemoConsumer"] executableWarmSharing regeneratedSharing
  where
    temporary = do
      parent <- getTemporaryDirectory
      (path, handle) <- openTempFile parent "tidepool-validation-memo"
      hClose handle
      removeFile path
      createDirectory path
      pure path

-- CHECK targets keep typed source failures while dependencies retain their
-- own failure boundary, including when either participates in a boot cycle.
checkedLoadBoundaryCompilation :: IO ()
checkedLoadBoundaryCompilation = bracket temporary removeDirectoryRecursive $ \root -> do
  let target = root </> "CheckedLoadTarget.hs"
      dependency = root </> "CheckedLoadDependency.hs"
      cycleA = root </> "CheckedLoadCycleA.hs"
      cycleB = root </> "CheckedLoadCycleB.hs"
      compile path = runPipelineSelected CheckedEnvironment path [root]
      expectTargetFailure label path = do
        result <- try (compile path) :: IO (Either SomeException CheckedEnvironmentResult)
        case result of
          Left failure | Just (_ :: SourceError) <- fromException failure -> pure ()
          Left failure -> fail (label ++ " lost its typed target error: " ++ show failure)
          Right _ -> fail (label ++ " accepted an authored duplicate instance")
  writeFile target $ unlines
    [ "module CheckedLoadTarget where"
    , "data Custom = Custom"
    , "instance Show Custom where show _ = \"first\""
    , "instance Show Custom where show _ = \"second\""
    ]
  expectTargetFailure "leaf CHECK" target
  writeFile dependency "module CheckedLoadDependency where\nvalue = missingDependencyName\n"
  writeFile target "module CheckedLoadTarget where\nimport CheckedLoadDependency\nvalue' = value\n"
  result <- try (compile target) :: IO (Either SomeException CheckedEnvironmentResult)
  case result of
    Left failure | Just (DependencySourceFailure _) <- fromException failure -> pure ()
    Left failure -> fail ("dependency error changed ownership: " ++ show failure)
    Right _ -> fail "CHECK accepted an invalid dependency"
  writeFile (root </> "CheckedLoadCycleA.hs-boot")
    "module CheckedLoadCycleA where\nvalue :: Int\n"
  writeFile cycleB $ unlines
    [ "module CheckedLoadCycleB where"
    , "import {-# SOURCE #-} CheckedLoadCycleA (value)"
    , "helper :: Int"
    , "helper = value"
    ]
  let validCycle = unlines
        [ "module CheckedLoadCycleA where"
        , "import CheckedLoadCycleB (helper)"
        , "value :: Int"
        , "value = helper"
        ]
  writeFile cycleA (validCycle ++ unlines
    [ "data Custom = Custom"
    , "instance Show Custom where show _ = \"first\""
    , "instance Show Custom where show _ = \"second\""
    ])
  expectTargetFailure "boot-cycle CHECK" cycleA
  writeFile cycleA validCycle
  writeFile target "module CheckedLoadTarget where\nimport CheckedLoadCycleA (value)\nresult = value\n"
  _ <- compile target
  pure ()
  where
    temporary = do
      parent <- getTemporaryDirectory
      (path, handle) <- openTempFile parent "tidepool-checked-load-boundary"
      hClose handle
      removeFile path
      createDirectory path
      pure path

-- Only type-of queries consume numbered probes; other results retain query order.
mixedInspectionCompilation :: IO ()
mixedInspectionCompilation = bracket temporary removeDirectoryRecursive $ \root -> do
  let target = root </> "MixedInspection.hs"
  writeFile target $ unlines
    [ "module MixedInspection where"
    , "__tidepool_inspect_0 = (7 :: Int)"
    , "__tidepool_inspect_1 = True"
    ]
  withResidentPipelineSelectedRequests [root] $ \runRequest ->
    runRequest (pure ()) $ \compiler -> do
      checked <- compiler CheckedEnvironment mempty GeneralCompile Nothing target [root] Nothing
      inspected <- runInspection
        (crHscEnv checked) (crTargetTcGblEnv checked)
        (crTargetRdrEnv checked) (crInspectionProbes checked)
        [InspectTypeOf "7", InspectNameInfo "missingInspectionName", InspectTypeOf "True"]
      case inspected of
        [InspectionType "7" first _, InspectionNotFound "missingInspectionName", InspectionType "True" second _] -> do
          assertContains "first query uses probe zero" "Int" first
          assertContains "non-type query leaves the second probe ordinal unchanged" "Bool" second
        other -> fail ("mixed inspection returned an unexpected result: " ++ show other)
  where
    temporary = do
      parent <- getTemporaryDirectory
      (path, handle) <- openTempFile parent "tidepool-mixed-inspection"
      hClose handle
      removeFile path
      createDirectory path
      pure path

-- Metadata compilation must not enter the target's executable pipeline.
-- A changed dependency must still be checked on the following request.
metadataCompilation :: IO ()
metadataCompilation = bracket temporary removeDirectoryRecursive $ \root -> do
  let dependency = root </> "MetadataDependency.hs"
      target = root </> "MetadataTarget.hs"
  writeFile dependency $ unlines
    [ "module MetadataDependency where"
    , "data Box a = Box a"
    , "value :: Box Int"
    , "value = Box 7"
    ]
  writeFile target $ unlines
    [ "module MetadataTarget where"
    , "import MetadataDependency"
    , "__tidepool_inspect_0 = value"
    ]
  recoveryClears <- newIORef (0 :: Int)
  withResidentPipelineSelectedRequests [root] $ \runRequest -> do
    runRequest (modifyIORef' recoveryClears (+ 1)) $ \compiler -> do
      checked <- compiler CheckedEnvironment mempty GeneralCompile Nothing target [root] Nothing
      assertEqual "checked target keeps its original owner" (mkModuleName "MetadataTarget")
        (moduleName (tcg_mod (crTargetTcGblEnv checked)))
      unless (Map.member "__tidepool_inspect_0" (crInspectionProbes checked)) $
        fail "checked target lost its typed inspection probe"
      unless (case lookupHpt (hsc_HPT (crHscEnv checked)) (mkModuleName "MetadataTarget") of
          Nothing -> True
          Just _ -> False) $
        fail "metadata leaf constructed an unused target interface"
      inspected <- runInspection
        (crHscEnv checked)
        (crTargetTcGblEnv checked)
        (crTargetRdrEnv checked)
        (crInspectionProbes checked)
        [InspectTypeOf "value", InspectModule "MetadataTarget" False,
          InspectModule "MetadataDependency" False, InspectModule "MissingMetadataModule" False]
      case inspected of
        [InspectionType "value" rendered _, InspectionBrowse "MetadataTarget" False entries,
            InspectionBrowse "MetadataDependency" False dependencies, InspectionModuleNotFound "MissingMetadataModule" _] -> do
          assertContains "inspection resolves the checked local probe" "Box Int" rendered
          assertEqual "checked target browsing uses its own exports"
            ["__tidepool_inspect_0"] (map infoName entries)
          unless (any ((== "value") . infoName) dependencies) $
            fail "metadata browsing lost its imported module interface"
        _ -> fail ("metadata inspection returned an unexpected result: " ++ show inspected)
      writeFile target $ unlines
        [ "module MetadataTarget (visible) where"
        , "import MetadataDependency"
        , "visible = value"
        , "hidden = value"
        ]
      restricted <- compiler CheckedEnvironment mempty GeneralCompile Nothing target [root] Nothing
      exported <- runInspection (crHscEnv restricted) (crTargetTcGblEnv restricted)
        (crTargetRdrEnv restricted) (crInspectionProbes restricted) [InspectModule "MetadataTarget" True]
      case exported of
        [InspectionBrowse "MetadataTarget" True entries] ->
          assertEqual "checked target explicit exports omit private and imported names"
            ["visible"] (map infoName entries)
        _ -> fail ("explicit export browse returned an unexpected result: " ++ show exported)
    successfulCloseClears <- readIORef recoveryClears
    assertEqual "successful close retains reusable recovery graphs" 0 successfulCloseClears
    writeFile dependency "module MetadataDependency where\nvalue = missingDependencyName\n"
    rejected <- try (runRequest (modifyIORef' recoveryClears (+ 1)) $ \compiler -> do
      _ <- compiler CheckedEnvironment mempty GeneralCompile Nothing target [root] Nothing
      pure ()) :: IO (Either DependencyLoadFailure ())
    case rejected of
      Left (DependencySourceFailure diagnostics) ->
        unless (any ((== DiagError) . dSeverity) diagnostics) $
          fail "metadata dependency rejection lost its source diagnostic"
      Left DependencyWorkerFailure -> fail "metadata dependency rejection became a worker failure"
      Right _ -> fail "metadata reused an invalid dependency"
    cleared <- readIORef recoveryClears
    assertEqual "failed attempt invalidates recovery graphs once; rejected close does not repeat it" 1 cleared
  where
    temporary = do
      parent <- getTemporaryDirectory
      (path, handle) <- openTempFile parent "tidepool-metadata"
      hClose handle
      removeFile path
      createDirectory path
      pure path

-- A source-less value interface activates the session pipeline. Canonical
-- finalization supplies every original interface/Core pair, while execution
-- demand selects bodies independently of the ordinary/session environment.
preparedSessionLeafCompilation :: IO ()
preparedSessionLeafCompilation = bracket temporary removeDirectoryRecursive $ \root -> do
  let scopeRoot = root </> "session"
      valueModule = SessionModule ValMod (Generation 1)
      seed = root </> "SessionSeed.hs"
      target = root </> "PreparedSessionLeaf.hs"
      unused = root </> "SessionUnused.hs"
      consumer = root </> "SessionConsumer.hs"
      unreachable = root </> "SessionUnreachable.hs"
      ordinary = root </> "OrdinaryFirst.hs"
      scope = SessionScope scopeRoot [valueModule] Nothing Nothing
  writeFile seed "module SessionSeed where\nseed = 1 :: Int\n"
  writeFile unused "module SessionUnused (unused) where\nunused :: Int\nunused = 5\n"
  writeFile consumer "module SessionConsumer (used) where\nimport SessionUnused (unused)\nused = unused + 1\n"
  writeFile unreachable "module SessionUnreachable (other) where\nother = 10 :: Int\n"
  writeFile ordinary "module OrdinaryFirst where\nimport SessionConsumer (used)\nimport SessionUnreachable ()\nresult = used\n"
  seeded <- runPipelineSelected PreparedStg seed [root]
  let environment = prHscEnv (pprPipelineResult seeded)
  iface <- mkThinSessionIface environment valueModule [(mkVarOcc "prior", intTy)]
  writeSessionIface environment scopeRoot valueModule iface
  writeFile target $ unlines
    [ "module PreparedSessionLeaf where"
    , "import Tidepool.Session.Val.G1 (prior)"
    , "import SessionConsumer (used)"
    , "import SessionUnreachable ()"
    , "__result = prior + used"
    ]
  withResidentPipelineSelected [root] $ \compiler -> do
    ordinaryPrepared <- compiler PreparedStg mempty GeneralCompile Nothing ordinary [root] Nothing
    ordinarySharing <- compilerProductSharing ordinaryPrepared
    unless ("SessionUnreachable" `notElem` preparedOwnerNames ordinaryPrepared
        && Map.member (mkModuleName "SessionUnreachable") (pprFinalizedModules ordinaryPrepared)) $
      fail "ordinary request lost validation-only ownership or prepared its unreachable import"
    prepared <- compiler PreparedStg mempty GeneralCompile (Just scope) target [root] Nothing
    preparedSharing <- compilerProductSharing prepared
    assertEqual "session execution demand selects only referenced source owners"
      ["PreparedSessionLeaf", "SessionConsumer", "SessionUnused"]
      (preparedOwnerNames prepared)
    unless (Map.member (mkModuleName "SessionUnreachable") (pprFinalizedModules prepared)) $
      fail "session request lost its validation-only canonical interface/Core owner"
    unless (Map.member (mkModuleName "PreparedSessionLeaf") (pprFinalizedModules prepared)) $
      fail "session leaf lacks its canonical interface/Core owner"
    assertCoreSharing "session tier retains preceding canonical owners" True
      ["SessionUnused", "SessionConsumer", "SessionUnreachable"] ordinarySharing preparedSharing
    assertStgSharing "session tier retains already prepared dependency bodies" True
      ["SessionUnused", "SessionConsumer"] ordinarySharing preparedSharing
    case prResultType (pprPipelineResult prepared) of
      Just inferred -> unless (eqType inferred intTy) (fail "session leaf changed its native result type")
      Nothing -> fail "session leaf lost its native result type"
    previousDrop <- lookupEnv "TIDEPOOL_TEST_DROP_MEMO_INTERFACE"
    regenerated <- (do
        setEnv "TIDEPOOL_TEST_DROP_MEMO_INTERFACE" "SessionUnused"
        compiler PreparedStg mempty GeneralCompile (Just scope) target [root] Nothing)
      `finally` maybe (unsetEnv "TIDEPOOL_TEST_DROP_MEMO_INTERFACE")
                      (setEnv "TIDEPOOL_TEST_DROP_MEMO_INTERFACE") previousDrop
    regeneratedSharing <- compilerProductSharing regenerated
    assertSameInterfaceEvidenceAndPreparedShape "session interface recovery restores the canonical prepared product" prepared regenerated
    assertCoreSharing "session tier rebuilds owner with missing retained interface" False
      ["SessionUnused"] preparedSharing regeneratedSharing
    assertStgSharing "session tier rebuilds affected producer and consumer bodies" False
      ["SessionUnused", "SessionConsumer"] preparedSharing regeneratedSharing
    writeFile unreachable "module SessionUnreachable (other) where\nother :: Int\nother = missingValidationOnlyName\n"
    rejected <- try (compiler PreparedStg mempty GeneralCompile (Just scope) target [root] Nothing)
      :: IO (Either DependencyLoadFailure PreparedPipelineResult)
    case rejected of
      Left (DependencySourceFailure diagnostics) ->
        unless (any ((== DiagError) . dSeverity) diagnostics) $
          fail "invalid validation-only source lost its source diagnostic"
      Left DependencyWorkerFailure -> fail "invalid validation-only source became a worker failure"
      Right _ -> fail "session execution demand skipped validation of an unprepared source owner"
    writeFile unreachable "module SessionUnreachable (other) where\nother = 10 :: Int\n"
    restored <- compiler PreparedStg mempty GeneralCompile (Just scope) target [root] Nothing
    assertSameInterfaceEvidenceAndPreparedShape "validation-only source recovers without expanding execution demand"
      regenerated restored
  where
    temporary = do
      parent <- getTemporaryDirectory
      (path, handle) <- openTempFile parent "tidepool-prepared-session-leaf"
      hClose handle
      removeFile path
      createDirectory path
      pure path

-- The first case is the retained public notebook input whose consumer
-- derives demand Generic before GHC reports duplicate declarations. The
-- variants distinguish actual class identities from their source spelling.
explicitGenericDerivationRecovery :: IO ()
explicitGenericDerivationRecovery = genericDerivationRecovery
  "Notebook.cell.hs" ["ScopePing", "ScopeTools"] []

qualifiedAndStandaloneGenericRecovery :: IO ()
qualifiedAndStandaloneGenericRecovery = genericDerivationRecovery
  "ResolvedVariants.cell.hs" ["Qualified", "Standalone", "Reexported"]
  ["Automatic", "ForeignIdentity"]

genericDerivationRecovery :: FilePath -> [String] -> [String] -> IO ()
genericDerivationRecovery fixture explicit automatic =
  withGenericCompiler fixture $ \compile plan -> do
    -- The exact authored derives are valid without their generated duplicates.
    -- Retain the automatic-only companions while checking this prerequisite.
    (_, baseline) <- checkCellInstances compile (retryCellInstancePlan (map GenericDuplicate explicit) plan)
    assertGenericInstances (explicit ++ automatic) baseline
    assertEqual "parser retains candidates until GHC resolves their class" True
      (all (`elem` map genericDeclarationTarget (cellPlanGenericDeclarations plan)) (explicit ++ automatic))
    (accepted, result) <- checkCellInstances compile plan
    assertEqual "authored Generic keeps its unique native instance" False
      (any (`elem` map genericDeclarationTarget (cellPlanGenericDeclarations accepted)) explicit)
    assertEqual "missing Generic and unrelated same-spelling classes retain companions" True
      (all (`elem` map genericDeclarationTarget (cellPlanGenericDeclarations accepted)) automatic)
    assertGenericInstances (explicit ++ automatic) result
    -- The accepted source also succeeds without the retry loop, so its
    -- validity cannot depend on swallowing a failed compiler operation.
    ordinary <- compile accepted
    assertGenericInstances (explicit ++ automatic) ordinary

authoredGenericConflictsRemainErrors :: IO ()
authoredGenericConflictsRemainErrors =
  withGenericCompiler "AuthoredConflict.cell.hs" $ \compile plan -> do
    let requireRefusal :: Either SomeException result -> IO ()
        requireRefusal outcome = case outcome of
          Right _ -> fail "conflicting authored Generic instances were accepted"
          Left failure -> case fromException failure of
            Just sourceError -> requireSourceDiagnostics (diagsFromSourceError sourceError)
            Nothing -> case fromException failure of
              Just (DependencySourceFailure diagnostics) -> requireSourceDiagnostics diagnostics
              _ -> fail ("authored Generic conflict lost its source failure: " ++ show failure)
        requireSourceDiagnostics diagnostics = unless
          (any ((== DiagError) . dSeverity) diagnostics)
          (fail "authored Generic refusal has no native error diagnostic")
    -- The same target and class compile with one real authored instance
    -- before either conflict refusal is allowed to satisfy this control.
    source <- readFile "test-cell-splitter/fixtures/explicit-generic/AuthoredConflictBaseline.cell.hs"
    baselinePlan <- genericDeclarationPlan source
    (_, baseline) <- checkCellInstances compile (retryCellInstancePlan [GenericDuplicate "Conflicting"] baselinePlan)
    assertGenericInstances ["Conflicting"] baseline
    -- Removing the generated candidate leaves the real authored conflict.
    -- Recovery must preserve that refusal rather than authorizing either one.
    authored <- try (compile (retryCellInstancePlan [GenericDuplicate "Conflicting"] plan))
      :: IO (Either SomeException CheckedEnvironmentResult)
    requireRefusal authored
    recovered <- try (checkCellInstances compile plan)
      :: IO (Either SomeException (CellSourcePlan, CheckedEnvironmentResult))
    requireRefusal recovered

withGenericCompiler
  :: FilePath
  -> ((CellSourcePlan -> IO CheckedEnvironmentResult) -> CellSourcePlan -> IO result)
  -> IO result
withGenericCompiler fixture use = bracket structuralDisplayDirectory removeDirectoryRecursive $ \root -> do
  effects <- requiredInput "TIDEPOOL_TEST_EFFECTS_DIR"
  prelude <- requiredInput "TIDEPOOL_PRELUDE_DIR"
  source <- readFile ("test-cell-splitter/fixtures/explicit-generic" </> fixture)
  plan <- genericDeclarationPlan source
  let includes = [root, "test-cell-splitter", effects, prelude]
      path = root </> "GenericDerivation.hs"
  withResidentPipelineSelectedRequests includes $ \runRequest ->
    runRequest (pure ()) $ \compiler -> do
      let compile current = do
            rendered <- either fail pure (renderCellCheckSource genericDerivationTemplate current)
            writeFile path rendered
            compiler CheckedEnvironment mempty
              (GeneratedInstanceCheck (cellGeneratedInstanceRecipe current) OriginalDeclarationCompile)
              Nothing path includes Nothing
      use compile plan

-- Match Main's declaration preparation boundary. The import prologue and
-- executable runs have their own segments; companion refinement consumes
-- one authored declaration run rather than a reconstructed whole-cell plan.
genericDeclarationPlan :: String -> IO CellSourcePlan
genericDeclarationPlan source = do
  whole <- analyzeOrderedCell genericDerivationTemplate source >>= either (fail . renderCellSplitError) pure
  case [segment | segment <- cellInferenceSegments whole
    , not (null (cellPlanGenericDeclarations segment))] of
    [segment] -> pure segment
    _ -> fail "Generic fixture did not select one original declaration segment"

assertGenericInstances :: [String] -> CheckedEnvironmentResult -> IO ()
assertGenericInstances targets result = do
  let environment = crTargetTcGblEnv result
      owned = [occNameString (nameOccName (tyConName constructor))
        | instance' <- tcg_insts environment
        , nameUnique (className (is_cls instance')) == genClassKey
        , ty <- is_tys instance'
        , Just (constructor, _) <- [splitTyConApp_maybe ty]
        , nameModule_maybe (tyConName constructor) == Just (tcg_mod environment)]
  unless (not (null targets)) (fail "Generic native control selected no targets")
  forM_ targets $ \target -> assertEqual ("unique native Generic instance for " ++ target)
    1 (length (filter (== target) owned))

genericDerivationTemplate :: String
genericDerivationTemplate = unlines
  [ "{-# LANGUAGE DeriveGeneric, StandaloneDeriving, FlexibleInstances, FlexibleContexts, UndecidableInstances #-}"
  , "{{CELL_PRAGMAS}}"
  , "module GenericDerivation where"
  , "{{CELL_IMPORTS}}"
  , "{{CELL_DECLS}}"
  , "__tidepoolCellExpression :: value -> Maybe ()"
  , "__tidepoolCellExpression _ = pure ()"
  , "__tidepool_cell_check = do { {{CELL_BODY}} } :: Maybe ()"
  ]

data DisplayTestScope = OrdinaryDisplayTest | LegacyDisplayScopeTest

optionalStructuralDisplayCapability :: IO ()
optionalStructuralDisplayCapability = bracket structuralDisplayDirectory removeDirectoryRecursive $ \root -> do
  effects <- requiredInput "TIDEPOOL_TEST_EFFECTS_DIR"
  prelude <- requiredInput "TIDEPOOL_PRELUDE_DIR"
  let includes = [root, "test-cell-splitter", effects, prelude]
      path = root </> "GenericDerivation.hs"
  withResidentPipelineSelectedRequests includes $ \runRequest ->
    forM_ [("NoUndecidableInstances",False),("UndecidableInstances",True)] $ \(extension,rich) -> do
      let source = unlines
            [ "{-# LANGUAGE " ++ extension ++ " #-}"
            , "import qualified Tidepool.Inspection.Display as CapabilityDisplay"
            , "data Capability = Capability Int"
            , "displayed = CapabilityDisplay.displayTree (Capability 7)"
            ]
      plan <- analyzeCell genericDerivationTemplate source >>= either (fail . renderCellSplitError) pure
      assertEqual "automatic Generic survives optional Display capability"
        ["Capability"] (map genericDeclarationTarget (cellPlanGenericDeclarations plan))
      assertEqual "structural Display follows the authored extension capability"
        (if rich then ["Capability"] else [])
        (map structuralDisplayTargetName (cellPlanStructuralDisplayTargets plan))
      rendered <- either fail pure (renderCellCheckSource genericDerivationTemplate plan)
      writeFile path rendered
      result <- runRequest (pure ()) $ \compiler ->
        compiler CheckedEnvironment mempty
          (GeneratedInstanceCheck (cellGeneratedInstanceRecipe plan) GeneralCompile)
          Nothing path includes Nothing
      assertGenericInstances ["Capability"] result
      let environment = crTargetTcGblEnv result
          localDisplay = [instance' | instance' <- tcg_insts environment
            , getOccString (className (is_cls instance')) == "Display"
            , ty <- is_tys instance'
            , Just (constructor,_) <- [splitTyConApp_maybe ty]
            , getOccString (tyConName constructor) == "Capability"
            , nameModule_maybe (tyConName constructor) == Just (tcg_mod environment)]
      assertEqual "checked displayTree application has exactly the selected local companion"
        (if rich then 1 else 0) (length localDisplay)

structuralDisplayCompilation :: DisplayTestScope -> FilePath -> IO ()
structuralDisplayCompilation LegacyDisplayScopeTest _ = bracket structuralDisplayDirectory removeDirectoryRecursive $ \root -> do
  let path = root </> "exact-scope.cbor"
      bytes = toStrictByteString (encodeListLen 7
        <> encodeString "TPEXACTSCOPE" <> encodeString "2"
        <> foldMap encodeString (replicate 2 (Text.replicate 64 "0"))
        <> encodeListLen 0 <> encodeListLen 0 <> encodeListLen 0)
  BS.writeFile path bytes
  result <- readExactScope path
  case result of
    Left _ -> pure ()
    Right _ -> fail "legacy scope authorized structural companion compilation"
  unchanged <- BS.readFile path
  unless (unchanged == bytes) (fail "legacy scope refusal changed its producer bytes")
structuralDisplayCompilation OrdinaryDisplayTest effectsRoot = bracket structuralDisplayDirectory removeDirectoryRecursive $ \root -> do
  source <- readFile "test-cell-splitter/DisplayFields.cell.hs"
  cell <- analyzeOrderedCell template source >>= either (fail . renderCellSplitError) pure
  (authored, plan) <- case (cellPlanItems cell, cellInferenceSegments cell) of
    ([header, declaration], [_, segment]) | cellAnalysisPrologueOnly header ->
      pure (cellAnalysisSource declaration, segment)
    _ -> fail "Display fixture requires one authored declaration group after its imports"
  let includes = ["lib", "test-cell-splitter", effectsRoot]
  withResidentPipelineSelectedRequests includes $ \runRequest -> runRequest (pure ()) $ \compiler -> do
    let compile current = do
          rendered <- either fail pure (renderCellCheckSource template current)
          let path = root </> "CellCheck.hs"
          writeFile path rendered
          compiler CheckedEnvironment mempty
            (GeneratedInstanceCheck (cellGeneratedInstanceRecipe current) GeneralCompile)
            Nothing path includes Nothing
    (accepted, _) <- checkCellInstances compile plan
    assertEqual "resolved authored Display instances retained" False
      (any (`elem` map structuralDisplayTargetName (cellPlanStructuralDisplayTargets accepted)) ["Custom", "Reexported"])
    assertEqual "resolved authored Generic instances retained" False
      (any (`elem` map genericDeclarationTarget (cellPlanGenericDeclarations accepted)) ["Authored", "Standalone", "Reexported"])
    assertEqual "unrelated qualified classes do not suppress generated instances" True
      ("ForeignClass" `elem` map structuralDisplayTargetName (cellPlanStructuralDisplayTargets accepted)
        && "ForeignClass" `elem` map genericDeclarationTarget (cellPlanGenericDeclarations accepted))
    assertEqual "specialized custom instance preserves general structure" True
      ("Special" `elem` map structuralDisplayTargetName (cellPlanStructuralDisplayTargets accepted))
    assertEqual "authored Show remains an explicit text rendering choice" True
      ("Presented" `elem` map structuralDisplayTargetName (cellPlanStructuralDisplayTargets accepted))
    assertEqual "authored Show keeps the automatic Generic" True
      ("Presented" `elem` map genericDeclarationTarget (cellPlanGenericDeclarations accepted))
    assertEqual "unsupported automatic Generic derivations omitted" False
      (any ((`elem` ["Poly", "HiddenPoly", "Unboxed"]) . genericDeclarationTarget) (cellPlanGenericDeclarations accepted))
    assertEqual "unsupported Generic has no structural companion" False
      (any ((`elem` ["Poly", "HiddenPoly", "Unboxed"]) . structuralDisplayTargetName) (cellPlanStructuralDisplayTargets accepted))
    assertEqual "authored Generic retains its structural companion" True
      (all (`elem` map structuralDisplayTargetName (cellPlanStructuralDisplayTargets accepted)) ["Authored", "Standalone"])
    -- Custom instances intentionally pack text. Inspect only what the
    -- compiler appended, and require the authored declarations to survive.
    assertContains "authored Display uses text" "Text.pack" authored
    generated <- maybe (fail "companion recovery changed authored declarations") pure
      (stripPrefix authored (concatMap cellAnalysisSource (cellPlanItems accepted)))
    assertContains "structural companion delegates once to Generic" ".genericDisplayTree" generated
    assertContains "parameterized representation context" ".Rep (Parameter a)" generated
    assertContains "symbolic datatype instance head" ".Display ((:+:) a b)" generated
    assertContains "recursive datatype companion" ".Display (Fields a)" generated
    assertContains "higher-kind field companion" ".Display (Higher f a)" generated
    assertContains "family field companion" ".Display (FamilyField a)" generated
    unless (not ("Text.pack" `isInfixOf` generated)) $
      fail "structural companions must not generate eager text conversion"
    _ <- compile accepted
    -- Carry the actual first plan's companion imports into a later plan. The
    -- second check exercises the generated-class singleton and GHC identity
    -- recovery with both old and new companion namespaces present.
    flags <- defaultParserDynFlags
    first <- analyzeOrderedCellWithImports [] flags template "data FirstPublication = FirstPublication Bool"
      >>= either (fail . renderCellSplitError) pure
    let inherited = prologueImports (cellPlanPrologue first)
    second <- analyzeOrderedCellWithImports inherited flags template "data SecondPublication = SecondPublication Bool"
      >>= either (fail . renderCellSplitError) pure
    let compose current previous = current {cellPlanPrologue=(cellPlanPrologue current)
          {prologueImports=previous ++ prologueImports (cellPlanPrologue current)}}
        check current = case cellInferenceSegments current of
          [segment] -> checkCellInstances compile segment
          _ -> fail "companion history did not produce one declaration stage"
    _ <- check first
    _ <- check (compose second inherited)
    shadow <- analyzeOrderedCellWithFlags flags template
      "import qualified CellDisplayExternal as TidepoolCompilerDisplayX\nimport qualified CellDisplayExternal as TidepoolCompilerGenericX"
      >>= either (fail . renderCellSplitError) pure
    let collision = inherited ++ prologueImports (cellPlanPrologue shadow)
    third <- analyzeOrderedCellWithImports collision flags template "data ThirdPublication = ThirdPublication Bool"
      >>= either (fail . renderCellSplitError) pure
    _ <- check (compose third collision)
    invalidSource <- readFile "test-cell-splitter/ExplicitInvalidGeneric.cell.hs"
    invalidPlan <- analyzeCell template invalidSource >>= either (fail . renderCellSplitError) pure
    invalid <- try (checkCellInstances compile invalidPlan)
      :: IO (Either SourceError (CellSourcePlan, CheckedEnvironmentResult))
    case invalid of
      Left _ -> pure ()
      Right _ -> fail "explicit invalid Generic instance must remain a user error"
  where
    template = unlines
      [ "{-# LANGUAGE OverloadedStrings, DeriveGeneric, StandaloneDeriving, FlexibleInstances, FlexibleContexts, UndecidableInstances #-}"
      , "{{CELL_PRAGMAS}}"
      , "module CellCheck where"
      , "{{CELL_IMPORTS}}"
      , "{{CELL_DECLS}}"
      , "__tidepool_cell_check = do { {{CELL_BODY}} } :: Maybe ()"
      ]

structuralDisplayDirectory :: IO FilePath
structuralDisplayDirectory = do
  parent <- getTemporaryDirectory
  (path, handle) <- openTempFile parent "tidepool-cell-display"
  hClose handle
  removeFile path
  createDirectory path
  pure path

-- Escaping callbacks have no authority after their owning transaction closes.
-- Rejection leaves the active or next transaction able to compile real source.
compilerLifecycleCompilation :: IO ()
compilerLifecycleCompilation = bracket temporary removeDirectoryRecursive $ \root -> do
  let target = root </> "CompilerLifecycle.hs"
      valid = "module CompilerLifecycle where\nanswer :: Int\nanswer = 42\n"
  writeFile target valid
  (releasedCompile, closedRunner) <- withResidentPipelineSelectedRequests [root] $ \runRequest -> do
    released <- runRequest (pure ()) $ \compiler -> do
      let compile = void (compiler CheckedEnvironment mempty GeneralCompile Nothing target [root] Nothing)
      assertRejected "nested transaction" (runRequest (pure ()) (\_ -> pure ()))
      compile
      assertRejected "compiler called on another thread" (onAnotherThread compile)
      compile
      pure compile
    assertRejected "compiler called after request release" released
    assertRejected "runner called on another thread" $
      onAnotherThread (runRequest (pure ()) (\_ -> pure ()))
    runRequest (pure ()) $ \compiler ->
      void (compiler CheckedEnvironment mempty GeneralCompile Nothing target [root] Nothing)
    externalRecovery <- newIORef (Nothing :: Maybe CheckedEnvironmentResult)
    recovered <- runRequest (writeIORef externalRecovery Nothing) $ \compiler -> do
      let compile = void (compiler CheckedEnvironment mempty GeneralCompile Nothing target [root] Nothing)
      observed <- compiler CheckedEnvironment mempty GeneralCompile Nothing target [root] Nothing
      writeIORef externalRecovery (Just observed)
      writeFile target "module CompilerLifecycle where\nanswer :: Int\nanswer = missing\n"
      assertRejected "invalid source" compile
      stale <- readIORef externalRecovery
      case stale of
        Nothing -> pure ()
        Just _ -> fail "source failure retained an external recovery observation before retry"
      writeFile target valid
      compiler CheckedEnvironment mempty GeneralCompile Nothing target [root] Nothing
    recoveredType <- fixtureBindingType "answer" (crTargetTcGblEnv recovered)
    unless (eqType recoveredType intTy) $
      fail "released request lost its completed typed result after source recovery"
    cancelled <- try (runRequest (pure ()) $ \compiler -> do
      _ <- compiler CheckedEnvironment mempty GeneralCompile Nothing target [root] Nothing
      throwIO ThreadKilled) :: IO (Either SomeException ())
    case cancelled of
      Left failure | fromException failure == Just ThreadKilled -> pure ()
      _ -> fail "request cancellation did not propagate"
    runRequest (pure ()) $ \compiler ->
      void (compiler CheckedEnvironment mempty GeneralCompile Nothing target [root] Nothing)
    pure (released, runRequest (pure ()) (\_ -> pure ()))
  assertRejected "compiler called after resident close" releasedCompile
  assertRejected "runner called after resident close" closedRunner
  where
    assertRejected label action = do
      result <- try action :: IO (Either SomeException ())
      case result of
        Left _ -> pure ()
        Right _ -> fail (label ++ " unexpectedly succeeded")
    onAnotherThread action = do
      settled <- newEmptyMVar
      _ <- forkIO ((try action :: IO (Either SomeException ())) >>= putMVar settled)
      takeMVar settled >>= either throwIO pure
    temporary = do
      parent <- getTemporaryDirectory
      (path, handle) <- openTempFile parent "tidepool-compiler-lifecycle"
      hClose handle
      removeFile path
      createDirectory path
      pure path

-- Object identity observes the compiler universe's immutable Core/STG payloads,
-- not the result wrappers or compiler session. Interface hashes and selected
-- owners independently check semantic equivalence.
data CompilerProductSharing = CompilerProductSharing
  { sharedCore :: Map.Map ModuleName (StableName CgGuts)
  , sharedStg :: Map.Map ModuleName (StableName [(CgStgTopBinding, IdSet)])
  }

compilerProductSharing :: PreparedPipelineResult -> IO CompilerProductSharing
compilerProductSharing prepared = do
  cores <- traverse (\owner -> evaluate (finalizedTidyGuts owner) >>= makeStableName)
    (pprFinalizedModules prepared)
  stg <- traverse (\owner -> evaluate (pmBindings owner) >>= makeStableName)
    (Map.fromList [(moduleName (pmModule owner), owner) | owner <- pprModules prepared])
  pure (CompilerProductSharing cores stg)

assertCoreSharing :: String -> Bool -> [String] -> CompilerProductSharing -> CompilerProductSharing -> IO ()
assertCoreSharing label expected owners before after = forM_ owners $ \owner -> do
  let name = mkModuleName owner
  case (Map.lookup name (sharedCore before), Map.lookup name (sharedCore after)) of
    (Just left, Just right) -> assertEqual (label ++ ": " ++ owner) expected (left == right)
    _ -> fail (label ++ ": missing finalized owner " ++ owner)

assertStgSharing :: String -> Bool -> [String] -> CompilerProductSharing -> CompilerProductSharing -> IO ()
assertStgSharing label expected owners before after = forM_ owners $ \owner -> do
  let name = mkModuleName owner
  case (Map.lookup name (sharedStg before), Map.lookup name (sharedStg after)) of
    (Just left, Just right) -> assertEqual (label ++ ": " ++ owner) expected (left == right)
    _ -> fail (label ++ ": missing prepared owner " ++ owner)

preparedOwnerNames :: PreparedPipelineResult -> [String]
preparedOwnerNames = sort . map (moduleNameString . moduleName . pmModule) . pprModules

assertSameInterfaceEvidenceAndPreparedShape :: String -> PreparedPipelineResult -> PreparedPipelineResult -> IO ()
assertSameInterfaceEvidenceAndPreparedShape label before after = do
  assertSameInterfaceEvidence label before after
  assertSamePreparedAbiAndShape label before after

assertSameInterfaceEvidence :: String -> PreparedPipelineResult -> PreparedPipelineResult -> IO ()
assertSameInterfaceEvidence label before after = do
  let interfaces = Map.map (mi_iface_hash . mi_final_exts . hm_iface . finalizedHomeModInfo)
        . pprFinalizedModules
  assertEqual (label ++ ": complete interface evidence") (interfaces before) (interfaces after)

-- ABI, selected bodies and typed result shape are independent of recompilation
-- evidence such as UsageFile. Binding counts observe inventory, not values.
assertSamePreparedAbiAndShape :: String -> PreparedPipelineResult -> PreparedPipelineResult -> IO ()
assertSamePreparedAbiAndShape label before after = do
  let interfaces = Map.map (mi_mod_hash . mi_final_exts . hm_iface . finalizedHomeModInfo)
        . pprFinalizedModules
  assertEqual (label ++ ": module ABI") (interfaces before) (interfaces after)
  assertEqual (label ++ ": selected prepared owners") (preparedOwnerNames before) (preparedOwnerNames after)
  assertEqual (label ++ ": merged binding inventory")
    (bindingGroupCount (prBindingFacts (pprPipelineResult before)))
    (bindingGroupCount (prBindingFacts (pprPipelineResult after)))
  case (prResultType (pprPipelineResult before), prResultType (pprPipelineResult after)) of
    (Just left, Just right) -> unless (eqType left right) (fail (label ++ ": result type changed"))
    (Nothing, Nothing) -> pure ()
    _ -> fail (label ++ ": result type disappeared")

memoLifecycleCompilation :: IO ()
memoLifecycleCompilation = bracket temporary removeDirectoryRecursive requestMemoLifecycle
  where
    temporary = do
      parent <- getTemporaryDirectory
      (path, handle) <- openTempFile parent "tidepool-memo-lifecycle"
      hClose handle
      removeFile path
      createDirectory path
      pure path

logicalCompilerSourcePath :: Module -> FilePath -> FilePath
logicalCompilerSourcePath owner physical = unitString (moduleUnit owner) </>
  moduleNameSlashes (moduleName owner) ++ takeExtension physical

requestMemoLifecycle :: FilePath -> IO ()
requestMemoLifecycle root = do
  let dependencyDir = root </> "Tidepool" </> "Session" </> "Lib"
      dependencyPath = dependencyDir </> "G1.hs"
      libraryPath = root </> "MemoLibrary.hs"
      targetPath = root </> "MemoTarget.hs"
      otherTargetPath = root </> "MemoOther.hs"
      validDependency = unlines
        [ "module Tidepool.Session.Lib.G1 (dependency) where"
        , "dependency :: Int"
        , "dependency = 41"
        ]
      invalidDependency = unlines
        [ "module Tidepool.Session.Lib.G1 (dependency) where"
        , "dependency :: Int"
        , "dependency = missing"
        ]
      validLibrary = "module MemoLibrary (one) where\none :: Int\none = 1\n"
      dependencies = ["Tidepool.Session.Lib.G1", "MemoLibrary"]
      libraryOwner = mkModule (stringToUnit "main") (mkModuleName "MemoLibrary")
      dependencyOwner = mkModule (stringToUnit "main")
        (renderSessionModule (SessionModule LibMod (Generation 1)))
  createDirectoryIfMissing True dependencyDir
  writeFile dependencyPath validDependency
  writeFile libraryPath validLibrary
  writeFile targetPath $ unlines
    [ "module MemoTarget where"
    , "import Tidepool.Session.Lib.G1 (dependency)"
    , "import MemoLibrary (one)"
    , "result :: Int"
    , "result = dependency + one"
    ]
  writeFile otherTargetPath "module MemoOther where\nother :: Int\nother = 2\n"
  withResidentPipelineSelectedRequests [root] $ \runRequest -> do
    let compileIn scope purpose compiler = compiler PreparedStg mempty purpose scope targetPath [root] Nothing
        compile = compileIn Nothing GeneralCompile
        incarnate = Just (SessionScope root [] Nothing (Just "7"))
        fresh = runRequest (pure ()) $ \compiler -> do
          result <- compile compiler
          sharing <- compilerProductSharing result
          pure (result, sharing)
    (anonymous, anonymousSharing) <- fresh
    (next, nextSharing) <- fresh
    assertSameInterfaceEvidenceAndPreparedShape "normal request cleanup preserves output" anonymous next
    assertCoreSharing "normal close retains completed ordinary dependencies" True
      ["MemoLibrary"] anonymousSharing nextSharing
    assertCoreSharing "anonymous session dependencies have no reusable incarnation" False
      ["Tidepool.Session.Lib.G1"] anonymousSharing nextSharing
    failedGraphs <- newIORef Nothing
    failedRequest <- try (runRequest (pure ()) $ \compiler -> do
      result <- compile compiler
      sharing <- compilerProductSharing result
      writeIORef failedGraphs (Just sharing)
      throwIO (userError "request failure after compile"))
      :: IO (Either SomeException ())
    case failedRequest of
      Left _ -> pure ()
      Right _ -> fail "exception cleanup probe unexpectedly succeeded"
    (afterException, afterExceptionSharing) <- fresh
    assertSameInterfaceEvidenceAndPreparedShape "exceptional cleanup preserves output" next afterException
    failedSharing <- readIORef failedGraphs >>= maybe (fail "exception probe did not reach compilation") pure
    assertCoreSharing "caller failure preserves completed ordinary dependencies" True
      ["MemoLibrary"] failedSharing afterExceptionSharing
    assertCoreSharing "caller failure does not authorize anonymous session reuse" False
      ["Tidepool.Session.Lib.G1"] failedSharing afterExceptionSharing

    -- Retention cannot bypass fresh source validation, even across requests.
    writeFile libraryPath "module MemoLibrary (one) where\none :: Int\none = missing\n"
    invalidLibrary <- try fresh :: IO (Either DependencyLoadFailure (PreparedPipelineResult, CompilerProductSharing))
    case invalidLibrary of
      Left (DependencySourceFailure diagnostics) ->
        unless (any (\diagnostic -> dSeverity diagnostic == DiagError
            && dFile diagnostic == Just (logicalCompilerSourcePath libraryOwner libraryPath, 3, 7, 3, 14)) diagnostics) $
          fail "changed ordinary dependency lost its exact source error"
      Left DependencyWorkerFailure -> fail "changed ordinary dependency became a worker failure"
      Right _ -> fail "changed invalid ordinary dependency reused a stale completed version"
    writeFile libraryPath validLibrary
    (restoredLibrary, restoredLibrarySharing) <- fresh
    assertSameInterfaceEvidenceAndPreparedShape "restored ordinary source preserves output" next restoredLibrary
    assertCoreSharing "refused source does not evict an earlier completed version" True
      ["MemoLibrary"] nextSharing restoredLibrarySharing
    runRequest (pure ()) $ \compiler -> do
      cold <- compileIn incarnate GeneralCompile compiler
      coldSharing <- compilerProductSharing cold
      warm <- compileIn incarnate InspectionTypeCompile compiler
      warmSharing <- compilerProductSharing warm
      assertSameInterfaceEvidenceAndPreparedShape "purpose change preserves native prepared result" cold warm
      assertCoreSharing "transaction reuses finalized dependencies" True dependencies coldSharing warmSharing
      assertStgSharing "transaction reuses prepared dependencies" True dependencies coldSharing warmSharing
      assertCoreSharing "purpose-sensitive target is fresh" False ["MemoTarget"] coldSharing warmSharing
      writeFile dependencyPath invalidDependency
      changed <- try (compileIn incarnate GeneralCompile compiler)
        :: IO (Either DependencyLoadFailure PreparedPipelineResult)
      case changed of
        Left (DependencySourceFailure diagnostics) ->
          unless (any (\diagnostic -> dSeverity diagnostic == DiagError
              && dFile diagnostic == Just (logicalCompilerSourcePath dependencyOwner dependencyPath, 3, 14, 3, 21)) diagnostics) $
            fail "changed invalid session dependency lost its exact source error"
        Left DependencyWorkerFailure -> fail "changed dependency became a worker failure"
        Right _ -> fail "changed invalid session dependency reused a stale memo entry"
      writeFile dependencyPath validDependency
      retry <- compileIn incarnate GeneralCompile compiler
      retrySharing <- compilerProductSharing retry
      assertSameInterfaceEvidenceAndPreparedShape "same-request retry restores output" cold retry
      assertCoreSharing "source rejection preserves earlier completed versions" True dependencies coldSharing retrySharing
    (restored, restoredSharing) <- runRequest (pure ()) $ \compiler -> do
      result <- compileIn incarnate GeneralCompile compiler
      sharing <- compilerProductSharing result
      pure (result, sharing)
    runRequest (pure ()) $ \compiler ->
      void (compiler PreparedStg mempty GeneralCompile Nothing otherTargetPath [root] Nothing)
    (following, followingSharing) <- runRequest (pure ()) $ \compiler -> do
      result <- compileIn incarnate GeneralCompile compiler
      sharing <- compilerProductSharing result
      pure (result, sharing)
    assertSameInterfaceEvidenceAndPreparedShape "fresh incarnated requests preserve prepared output" restored following
    assertCoreSharing "same incarnation reuses dependencies across unrelated requests" True dependencies restoredSharing followingSharing
    (_, differentIncarnationSharing) <- runRequest (pure ()) $ \compiler -> do
      result <- compileIn (Just (SessionScope root [] Nothing (Just "8"))) GeneralCompile compiler
      sharing <- compilerProductSharing result
      pure (result, sharing)
    assertCoreSharing "ordinary dependencies survive an incarnation change" True
      ["MemoLibrary"] followingSharing differentIncarnationSharing
    assertCoreSharing "a different incarnation cannot borrow session versions" False
      ["Tidepool.Session.Lib.G1"] followingSharing differentIncarnationSharing

captureStderr :: FilePath -> String -> IO a -> IO (a, String)
captureStderr root label action = do
  (path, handle) <- openTempFile root label
  saved <- hDuplicate stderr
  result <- (hDuplicateTo handle stderr >> action) `finally` do
    hFlush stderr
    hDuplicateTo saved stderr
    hClose saved
    hClose handle
  output <- readFile' path
  removeFile path
  pure (result, output)

interfaceMeasurementDiagnostics :: IO ()
interfaceMeasurementDiagnostics = bracket temporary removeDirectoryRecursive $ \root -> do
  (_, output) <- captureStderr root "interface-measurements" $ do
    _ <- measureModuleInterface True 101 "Checked" CheckedEnvironmentInterface HptMiss (pure ())
    _ <- measureModuleInterface True 102 "Registered" SessionRegistrationInterface MemoMiss (pure ())
    pure ()
  case filter (isPrefixOf "tidepool-timing-module-detail ") (lines output) of
    [checked, registered] -> do
      validateInterfaceMeasurement "Checked" "checked_environment" "hpt_miss" checked
      validateInterfaceMeasurement "Registered" "session_registration" "memo_miss" registered
    rows -> fail ("expected two interface measurement rows, got " ++ show rows)
  where
    temporary = do
      parent <- getTemporaryDirectory
      (path, handle) <- openTempFile parent "tidepool-interface-measurements"
      hClose handle
      removeFile path
      createDirectory path
      pure path

-- | GHC's own "Ambiguous occurrence" diagnostic already names each candidate,
-- but not in a form a model can paste back as a fix, and it never says what
-- to do. 'Tidepool.DiagJson.envelopeToDiag' appends one line naming every
-- candidate in copyable, fully-qualified form plus the two fixes: qualify
-- the use, or hide one import. This compiles a genuine two-import ambiguity
-- through the typed target diagnostic path and checks the same renderer
-- used by the worker completion renderer: both qualified candidates and fixes.
ambiguousOccurrenceHintCompilation :: IO ()
ambiguousOccurrenceHintCompilation = bracket temporary removeDirectoryRecursive $ \root -> do
  let reviewPath = root </> "Review.hs"
      workPath = root </> "Work.hs"
      targetPath = root </> "AmbiguousTarget.hs"
  writeFile reviewPath $ unlines
    [ "module Review (candidateSummary) where"
    , "candidateSummary :: Int"
    , "candidateSummary = 1"
    ]
  writeFile workPath $ unlines
    [ "module Work (candidateSummary) where"
    , "candidateSummary :: Int"
    , "candidateSummary = 2"
    ]
  writeFile targetPath $ unlines
    [ "module AmbiguousTarget where"
    , "import Review"
    , "import Work"
    , "result :: Int"
    , "result = candidateSummary"
    ]
  withResidentPipelineSelectedRequests [root] $ \runRequest -> do
    rejected <- try (runRequest (pure ()) $ \compiler ->
        compiler CheckedEnvironment mempty GeneralCompile Nothing targetPath [root] Nothing)
      :: IO (Either SourceError CheckedEnvironmentResult)
    case rejected of
      Right _ -> fail "ambiguous candidateSummary occurrence unexpectedly compiled"
      Left sourceError -> do
        let diagnostics = diagsFromSourceError sourceError
        unless (any ((/= Nothing) . dFile) diagnostics) $
          fail "ambiguous occurrence lost its source span"
        let rendered = intercalate "\n" (map dMessage diagnostics)
        assertContains "ambiguous occurrence names the first qualified candidate"
          "Review.candidateSummary" rendered
        assertContains "ambiguous occurrence names the second qualified candidate"
          "Work.candidateSummary" rendered
        assertContains "ambiguous occurrence suggests qualifying the use"
          "qualify the use" rendered
        assertContains "ambiguous occurrence suggests hiding an import"
          "hide one import" rendered
  where
    temporary = do
      parent <- getTemporaryDirectory
      (path, handle) <- openTempFile parent "tidepool-ambiguous-occurrence"
      hClose handle
      removeFile path
      createDirectory path
      pure path

validateInterfaceMeasurement :: String -> String -> String -> String -> IO ()
validateInterfaceMeasurement expectedModule expectedStage expectedReuse row = do
  assertEqual "interface measurement module" (Just expectedModule) (field "module")
  assertEqual "interface measurement parent" (Just "module_interface") (field "parent")
  assertEqual "interface measurement phase" (Just "make_iface") (field "phase")
  assertEqual "interface measurement stage" (Just expectedStage) (field "stage")
  assertEqual "interface measurement reuse" (Just expectedReuse) (field "reuse")
  forM_ ["request", "ms", "wall_ns", "cpu_ns"] assertDecimal
  assertEqual "RTS counter scope" (Just "process_delta") (field "rts_scope")
  case field "rts" of
    Just "enabled" -> forM_ rtsCounters assertDecimal
    Just "unavailable" -> forM_ rtsCounters $ \name ->
      assertEqual ("unavailable RTS counter " ++ name) (Just "unavailable") (field name)
    status -> fail ("unexpected RTS availability in interface measurement: " ++ show status)
  where
    fields =
      [ (name, drop 1 value)
      | token <- words row
      , let (name, value) = break (== '=') token
      , not (null value)
      ]
    field name = lookup name fields
    assertDecimal name = case field name of
      Just value | not (null value) && all isDigit value -> pure ()
      value -> fail ("non-decimal interface measurement field " ++ name ++ ": " ++ show value)
    rtsCounters = ["allocated_bytes", "gc_cpu_ns", "gc_elapsed_ns", "gcs"]

semicolonStatementRefinement :: DynFlags -> IO ()
semicolonStatementRefinement flags = do
  forM_ cases $ \(label, statements, expected) -> do
    newline <- analyze (intercalate "\n" statements)
    inline <- analyze (intercalate "; " statements)
    assertEqual (label ++ " newline statement identities") expected (identities newline)
    assertEqual (label ++ " semicolon statement identities") expected (identities inline)
    assertEqual (label ++ " ordered authored ordinals") [0 .. length statements - 1]
      (map cellAnalysisSourceOrdinal (concatMap cellAnalysisSourceItems inline))
    assertEqual (label ++ " positioned text retains exact authored AST slices") statements
      (map authoredSlice inline)
    forM_ inline $ \item -> do
      tokens <- split flags (cellAnalysisSource item)
      case tokens of
        first : _ -> assertEqual (label ++ " rendered first token keeps original column")
          (cellStartColumn (cellAnalysisSpan item)) (cellStartColumn (cellSourceSpan first))
        [] -> fail (label ++ ": positioned statement has no actual GHC tokens")
  coordinates <- analyze "pure \"λ;γ\";\tpure \"δ\""
  assertEqual "Unicode and tab source slices" ["pure \"λ;γ\"", "pure \"δ\""]
    (map authoredSlice coordinates)
  assertEqual "GHC tab columns in original source" [1, 17]
    (map (cellStartColumn . cellAnalysisSpan) coordinates)
  indented <- analyze "\n  pure \"a\"; pure \"b\""
  assertEqual "indented statements preserve exact authored token slices"
    ["pure \"a\"", "pure \"b\""] (map authoredSlice indented)
  assertEqual "positioned text separates source prefix from authored slice"
    ["  pure \"a\"", "            pure \"b\""] (map cellAnalysisSource indented)
  assertEqual "leading blank line remains in authored coordinates" [2, 2]
    (map (cellStartLine . cellAnalysisSpan) indented)
  assertEqual "non-column-one original items preserve parser columns" [3, 13]
    (map (cellStartColumn . cellAnalysisSpan) indented)
  comments <- analyze "pure (17 :: Int); {- not; a; statement -} pure (19 :: Int) -- trailing; comment"
  assertEqual "comment semicolons do not become statements" [KExpr, KExpr]
    (map (sbKind . cellAnalysisVerdict) comments)
  assertEqual "trailing comment cannot swallow parser terminal"
    ["pure (17 :: Int)", "pure (19 :: Int)"] (map authoredSlice comments)
  multiline <- analyze "pure (); let first = (1 :: Int)\n             second = first + 1"
  assertEqual "later inline implicit let retains complete binder group"
    [(KExpr, Nothing, []), (KBind, Just LetBinding, ["first", "second"])] (identities multiline)
  assertEqual "first-line positioning preserves implicit let layout"
    ["pure ()", "         let first = (1 :: Int)\n             second = first + 1"]
    (map cellAnalysisSource multiline)
  forM_ ["pure ();", "pure (); -- trailing; comment", "; pure ()"] $ \source -> do
    separators <- analyze source
    assertEqual "parser-owned empty separators do not create authored statements"
      [(KExpr, Nothing, [])] (identities separators)
  empty <- analyze "-- only; a comment\n"
  assertEqual "comment-only cell has no executable statements" [] empty
  declarations <- analyze "identity :: a -> a; identity value = value"
  assertEqual "same-line authored declarations remain one original" [KDecl]
    (map (sbKind . cellAnalysisVerdict) declarations)
  forM_ ["answer <- ; pure answer", "answer <-", "answer <- do", "do", "answer <- do -- empty",
         "answer <- pure 1 {-# LINE 42 \"other.hs\" #-}"] $ \source -> do
    malformed <- analyzeOrderedCellWithFlags flags checkTemplate source
    case malformed of
      Left CellStatementParseFailure {} -> pure ()
      Left rejection -> do
        diagnostics <- splitDiagnostics rejection
        case diagnostics of
          Diag (Just ("<cell>", 1, _, 1, end)) DiagError _ : _
            | end <= length source + 1 -> pure ()
          _ -> fail ("statement diagnostic escaped authored source: " ++ show diagnostics)
      _ -> fail ("invalid statement boundary for " ++ show source ++ ": " ++ show malformed)
  where
    analyze source = analyzeOrderedCellWithFlags flags checkTemplate source
      >>= either (fail . renderCellSplitError) (pure . cellPlanItems)
    identities = map (\item ->
      (sbKind (cellAnalysisVerdict item), cellAnalysisBindingForm item,
        sbBinders (cellAnalysisVerdict item)))
    authoredSlice = dropWhile (== ' ') . cellAnalysisSource
    cases =
      [ ("two observations", ["pure (17 :: Int)", "pure (19 :: Int)"],
          [(KExpr, Nothing, []), (KExpr, Nothing, [])])
      , ("action and observation", ["answer <- pure (7 :: Int)", "pure answer"],
          [(KBind, Just ActionBinding, ["answer"]), (KExpr, Nothing, [])])
      , ("let declarations retain nested semicolons",
          ["let { identity value = value; constant value _ = value }", "pure (identity (7 :: Int))"],
          [(KBind, Just LetBinding, ["identity", "constant"]), (KExpr, Nothing, [])])
      , ("nested explicit do", ["answer <- do { pure (); pure (7 :: Int) }", "pure answer"],
          [(KBind, Just ActionBinding, ["answer"]), (KExpr, Nothing, [])])
      , ("nested implicit do", ["answer <- (do\n  pure ()\n  pure (7 :: Int))", "pure answer"],
          [(KBind, Just ActionBinding, ["answer"]), (KExpr, Nothing, [])])
      , ("strings", ["pure \"left;right\"", "pure \"next\""],
          [(KExpr, Nothing, []), (KExpr, Nothing, [])])
      , ("quasiquotes", ["quoted <- [q|left;right|]", "pure quoted"],
          [(KBind, Just ActionBinding, ["quoted"]), (KExpr, Nothing, [])])
      ]

lexicalIslands :: DynFlags -> IO ()
lexicalIslands flags = do
  items <- split flags lexicalCell
  assertEqual "lexical item count" 6 (length items)
  assertEqual
    "lexical starts"
    [1, 5, 6, 10, 15, 21]
    (map (cellStartLine . cellSourceSpan) items)
  assertEqual
    "lexical kinds"
    [KDecl, KDecl, KDecl, KBind, KBind, KExpr]
    (map (sbKind . classifyWithFlags flags . cellSourceText) items)
  quasiquote <- sourceAt 3 items
  multiline <- sourceAt 4 items
  assertContains "quasiquote body" "echo right\n|]" quasiquote
  assertContains "multiline body" "column-one\n\nstill string" multiline
  where
    lexicalCell =
      unlines
        [ "data Verdict"
        , "  = Accept String"
        , "  | Repair [String]"
        , ""
        , "score :: Verdict -> Int"
        , "score = \\case"
        , "  Accept _ -> 1"
        , "  Repair xs -> negate (length xs)"
        , ""
        , "reviewers <- [bash|"
        , "echo left"
        , ""
        , "echo right"
        , "|]"
        , "text <- pure \"\"\""
        , "column-one"
        , ""
        , "still string"
        , "\"\"\""
        , ""
        , "case text of"
        , "  _ -> reviewers"
        ]

-- Build each slice independently, including the trivia that belongs to the
-- end of the previous item. Compare physical source and spans in the same
-- run, so a correct count cannot conceal a shifted cursor.
lexicalCursorHistories :: DynFlags -> IO ()
lexicalCursorHistories flags = do
  let examples =
        [ (["a <- pure \"α😀\"", "-- trailing"], Nothing)
        , (["(a,", "b) <- pure (1, 2)", ""], Nothing)
        , (["n = 1", "  + 2", "{- nowhere", "x <- pure 4", "-}"], Nothing)
        , (["pure a +  -- incomplete"], Just "+")
        , (["payload <- [bash|", "echo text", "|]"], Nothing)
        ]
      source = unlines . fst
      propertyValue slices =
        let input = "-- heading\n\n" ++ concatMap source slices
            expected = zip3 (scanl (+) 3 (map (length . fst) slices)) (map source slices) (map snd slices)
            receipt item = (cellStartLine (cellSourceSpan item), cellSourceText item, cellSourceDanglingOperator item)
         in QC.cover 25 (length slices > 10) "many slices"
              $ QC.cover 25 (any ((== Just "+") . snd) slices) "trailing operator"
              $ QC.counterexample input ((map receipt <$> splitCellWithFlags flags input) QC.=== Right expected)
  result <- QC.quickCheckWithResult QC.stdArgs {QC.maxSuccess=100} $
    QC.checkCoverage (QC.forAllShrink (QC.listOf (QC.elements examples)) (QC.shrinkList (const [])) propertyValue)
  unless (QC.isSuccess result) (fail "cell cursor lost an authored boundary")

commentsPragmasAndLayout :: DynFlags -> IO ()
commentsPragmasAndLayout flags = do
  items <- split flags layoutCell
  assertEqual "layout item count" 4 (length items)
  assertEqual
    "layout starts"
    [1, 2, 8, 12]
    (map (cellStartLine . cellSourceSpan) items)
  pragma <- sourceAt 0 items
  commented <- sourceAt 1 items
  withWhere <- sourceAt 2 items
  assertContains "pragma remains intact" "MultilineStrings" pragma
  assertContains "nested comment remains intact" "{- inner -}" commented
  assertContains "where remains continuation" "  where\n    answer = 1" withWhere
  assertEqual
    "layout kinds after pragma"
    [KDecl, KDecl, KBind]
    (map (sbKind . classifyWithFlags flags . cellSourceText) (drop 1 items))
  where
    layoutCell =
      unlines
        [ "{-# LANGUAGE MultilineStrings #-}"
        , "value ="
        , "  {- outer"
        , "     {- inner -}"
        , "  -}"
        , "  1"
        , ""
        , "withWhere x = answer + x"
        , "  where"
        , "    answer = 1"
        , ""
        , "next <- pure (withWhere value)"
        ]

declarationsBecomeOneCellItem :: DynFlags -> IO ()
declarationsBecomeOneCellItem flags = do
  analyzed <- analyzeCellWithFlags flags checkTemplate cell
  case analyzed of
    Left failure -> fail ("cell analysis failed: " ++ show failure)
    Right plan -> do
      let items = cellPlanItems plan
      assertEqual "grouped cell item count" 3 (length items)
      assertEqual
        "grouped cell kinds"
        [KDecl, KBind, KExpr]
        (map (sbKind . cellAnalysisVerdict) items)
      case items of
        declaration : _ -> do
          let source = cellAnalysisSource declaration
          assertContains "group includes signature" "evenCell :: Int -> Bool" source
          assertContains "group includes first equation" "evenCell 0 = True" source
          assertContains "group includes mutual reference" "oddCell n = evenCell" source
          assertEqual
            "group retains declaration ordinals"
            [0..5]
            (map cellAnalysisSourceOrdinal (cellAnalysisSourceItems declaration))
          assertEqual
            "group retains declaration starts"
            [1..6]
            (map
              (cellStartLine . cellAnalysisSourceSpan)
              (cellAnalysisSourceItems declaration))
        [] -> fail "grouped cell returned no declaration item"
  where
    cell = unlines
      [ "evenCell :: Int -> Bool"
      , "evenCell 0 = True"
      , "evenCell n = oddCell (n - 1)"
      , "oddCell :: Int -> Bool"
      , "oddCell 0 = False"
      , "oddCell n = evenCell (n - 1)"
      , "answer <- pure (evenCell 4)"
      , "answer"
      ]

checkTemplate :: String
checkTemplate = unlines
  [ "{-# LANGUAGE LambdaCase, QuasiQuotes, MultilineStrings, StandaloneDeriving #-}"
  , "{{CELL_PRAGMAS}}"
  , "module CellCheck where"
  , "import GHC.Generics (Generic)"
  , "{{CELL_IMPORTS}}"
  , "{{CELL_DECLS}}"
  , "__tidepool_cell_check = do { {{CELL_BODY}} }"
  ]

automaticGenericPlans :: DynFlags -> IO ()
automaticGenericPlans flags = do
  result <- analyzeCellWithFlags flags checkTemplate source
  case result of
    Left failure -> fail ("automatic Generic plan failed: " ++ renderCellSplitError failure)
    Right plan -> case cellPlanItems plan of
      declaration : _ -> do
        let rendered = cellAnalysisSource declaration
        assertEqual "generated helper imports retain exact intent"
          [ProtectedCompilerImport | _ <- prologueImports (cellPlanPrologue plan)]
          (map locatedImportIntent (prologueImports (cellPlanPrologue plan)))
        assertContains "parameterized data instance" "deriving instance TidepoolCompilerGeneric.Generic (Packet a)" rendered
        assertContains "parameterized newtype instance" "deriving instance TidepoolCompilerGeneric.Generic (Wrapper a)" rendered
        assertEqual "generated instances are not receipt items" [0..7]
          (map cellAnalysisSourceOrdinal (cellAnalysisSourceItems declaration))
        assertContains "authored class identity is deferred to GHC" "Generic (Explicit)" rendered
        assertEqual "standalone candidate awaits typed identity resolution" 2
          (occurrences "Generic (Manual a)" rendered)
        unless (not ("Generic (Witness a)" `isInfixOf` rendered)) $
          fail "GADT received an automatic Generic instance"
        unless (not ("Generic (Hidden a)" `isInfixOf` rendered)) $
          fail "existential received an automatic Generic instance"
        checked <- either fail pure (renderCellCheckSource checkTemplate plan)
        assertContains "check source carries generated declaration"
          "deriving instance TidepoolCompilerGeneric.Generic (Packet a)" checked
      [] -> fail "automatic Generic cell omitted declaration item"
  batch <- analyzeOrderedCellWithFlags flags checkTemplate
    "{-# LANGUAGE StandaloneDeriving, UndecidableInstances #-}\ndata A = A; data B b = B b"
    >>= either (fail . renderCellSplitError) pure
  assertEqual "a declaration batch retains its ordered Generic candidates" ["A", "B"]
    (map genericDeclarationTarget (cellPlanGenericDeclarations batch))
  assertEqual "a declaration batch retains its ordered Display applications" ["(A)", "(B b)"]
    (map structuralDisplayTargetApplication (cellPlanStructuralDisplayTargets batch))
  inheritedCompanionNamespaces flags
  parsedImportOriginChecks flags
  where
    source = unlines
      [ "{-# LANGUAGE GADTs, StandaloneDeriving, ExistentialQuantification #-}"
      , "data Packet a = Packet (a -> a) a"
      , "newtype Wrapper a = Wrapper (Packet a)"
      , "data Explicit = Explicit deriving Generic"
      , "data Manual a = Manual a"
      , "deriving instance Generic (Manual a)"
      , "data Witness a where"
      , "  Witness :: Int -> Witness Int"
      , "data Hidden a = forall b. Hidden b"
      ]

-- Repeated planning preserves prior import provenance and reserves every
-- parsed namespace, including aliases belonging to unrelated modules.
inheritedCompanionNamespaces :: DynFlags -> IO ()
inheritedCompanionNamespaces flags = do
  let template = "{-# LANGUAGE UndecidableInstances #-}\n" ++ checkTemplate
  first <- analyzeOrderedCellWithFlags flags template "data First = First Bool"
    >>= either (fail . renderCellSplitError) pure
  shadow <- analyzeOrderedCellWithFlags flags template
    "import qualified Data.List as TidepoolCompilerDisplayX\nimport qualified Data.Maybe as TidepoolCompilerGenericX"
    >>= either (fail . renderCellSplitError) pure
  let inherited = prologueImports (cellPlanPrologue first) ++ prologueImports (cellPlanPrologue shadow)
      source = "import qualified Data.Either as TidepoolCompilerDisplayXX\ndata Next = Next Bool"
      issue = analyzeOrderedCellWithImports inherited flags template source
        >>= either (fail . renderCellSplitError) pure
      reserved = Set.fromList (concatMap locatedImportNamespaces inherited)
  next <- issue
  readmitted <- issue
  assertEqual "plan issuance and readmission choose the same companions" next readmitted
  let fresh = filter ((== ProtectedCompilerImport) . locatedImportIntent)
        (prologueImports (cellPlanPrologue next))
      aliases = [last (locatedImportNamespaces imported) | imported <- fresh]
  unless (length aliases == 2 && all (`Set.notMember` reserved) aliases) $
    fail ("compiler companion namespaces overlap inherited imports: " ++ show (map moduleNameString aliases, map moduleNameString (Set.toList reserved), map locatedImportSource fresh))
  assertEqual "authored alias also remains reserved" False
    (cellPlanStructuralDisplayAlias next == "TidepoolCompilerDisplayXX")
  assertEqual "inherited imports are not reissued in the new plan" 3
    (length (prologueImports (cellPlanPrologue next)))

-- These are parser/renderer observations, not executable source grants. Each
-- variation uses the same actual recipe/captured-byte census as World demand.
parsedImportOriginChecks :: DynFlags -> IO ()
parsedImportOriginChecks flags = bracket temporary removeDirectoryRecursive $ \directory -> do
  let source = "import qualified Data.List\n  as AuthoredList\ndata RoleMarker = RoleMarker\n"
      templates = map ("{-# LANGUAGE UndecidableInstances #-}\n" ++) [checkTemplate
        , "-- π λ before the header\n" ++ checkTemplate
        , replaceHeader "import qualified Data.Char as First; {- 🍵 -} import qualified Data.Char as Second\n"
        , Text.unpack (Text.replace "import GHC.Generics (Generic)"
            "import GHC.Generics\n  (Generic)" (Text.pack checkTemplate))
        , replaceHeader "{-# LINE 900 \"virtual-role-source.hs\" #-}\n"
        , replaceHeader "{- multi-line\n import qualified Fake -- not an import\n λ comment -}\n"]
      replaceHeader addition = Text.unpack (Text.replace "module CellCheck where\n"
        (Text.pack ("module CellCheck where\n" ++ addition)) (Text.pack checkTemplate))
  forM_ templates $ \template -> do
    selected <- templateParserFlags flags template >>= either (fail . renderCellSplitError) pure
    plan <- analyzeOrderedCellWithFlags selected template source >>= either (fail . renderCellSplitError) pure
    let path = directory </> "CellCheck.hs"
    (rendering,offset) <- either fail pure (renderCellCheckSourceWithImports template plan)
    mapped <- either fail pure (captureProtectedTemplateImportsAt "{{CELL_IMPORTS}}" selected template
      >>= renderProtectedTemplateImports offset)
    let rendered = importRenderingSource rendering
    writeFile path rendered
    recipe <- generatedCheckingTemplateRecipeWithImportRendering selected (CheckedTemplateImports [] [])
      mapped template rendering path "CellCheck" >>= either fail pure
    captured <- captureGeneratedScaffoldSource recipe path >>= either fail pure
    imports <- either fail pure (parseCapturedGeneratedImports selected captured)
    let parsed = capturedParsedSource (capturedGeneratedImportSyntax imports)
        origins = map capturedGeneratedImportOccurrenceOrigin (capturedGeneratedImportOccurrences imports)
        observations = zip [moduleNameString (unLoc (ideclName (unLoc imported)))
          | imported <- hsmodImports (unLoc parsed)] origins
    assertEqual "authored multiline import origin" [AuthoredCurrent]
      [origin | ("Data.List",origin) <- observations]
    assertEqual "automatic Display import stays compiler-only" [ProtectedCompiler]
      [origin | ("Tidepool.Inspection.Display",origin) <- observations]
    unless (not (null [() | ("GHC.Generics",ProtectedCompiler) <- observations]))
      (fail "role census did not observe the actual generated Generic import")
    assertEqual "block comment cannot add a protected template root" []
      [origin | ("Fake",origin) <- observations]
    when ("Data.Char as Second" `isInfixOf` template) $ do
      assertEqual "same-line protected imports" [ProtectedTemplate,ProtectedTemplate]
        [origin | ("Data.Char",origin) <- observations]
      let changed = Text.unpack (Text.replace "as Second" "as MovedX" (Text.pack rendered))
      unless (changed /= rendered) (fail "same-line import control did not change its second occurrence")
      rejected <- generatedCheckingTemplateRecipeWithImportRendering selected (CheckedTemplateImports [] [])
        mapped template (literalImportRendering changed) path "CellCheck"
      case rejected of
        Left _ -> pure ()
        Right _ -> fail "same-line import check missed the changed second occurrence"
    incomplete <- generatedCheckingTemplateRecipeWithImportRendering selected (CheckedTemplateImports [] [])
      mapped template (literalImportRendering rendered) path "CellCheck" >>= either fail pure
    missing <- captureGeneratedScaffoldSource incomplete path >>= either fail pure
    unless (case parseCapturedGeneratedImports selected missing of Left _ -> True; Right _ -> False)
      (fail "missing occurrence roles were reconstructed from rendered imports")
  where
    temporary = do
      parent <- getTemporaryDirectory
      (path,handle) <- openTempFile parent "tidepool-import-origins"
      hClose handle
      removeFile path
      createDirectory path
      pure path

noStandaloneDerivingLeavesCellUntouched :: DynFlags -> IO ()
noStandaloneDerivingLeavesCellUntouched flags = do
  result <- analyzeCellWithFlags flags checkTemplate source
  case result of
    Right plan -> case cellPlanItems plan of
      declaration : _ -> unless (not ("deriving instance Generic" `isInfixOf` cellAnalysisSource declaration)) $
        fail "NoStandaloneDeriving must suppress generated Generic syntax"
      [] -> fail "NoStandaloneDeriving cell omitted declaration item"
    Left failure -> fail ("NoStandaloneDeriving plan failed: " ++ renderCellSplitError failure)
  where
    source = unlines
      [ "{-# LANGUAGE NoStandaloneDeriving #-}"
      , "data Local = Local Int"
      ]

-- | A display-expression cell whose last real token is an infix operator
-- (e.g. a model typo like @respond ("...") .@) must be rejected with a
-- direct diagnostic at check time, before 'renderExecutable' would wrap it
-- in a synthesized left section and turn the missing operand into a
-- confusing type error instead of a clear syntax error. A trailing operator
-- that is followed by more of the SAME item on a later line (a legitimate
-- multi-line operator chain, operator leading or trailing) must not be
-- rejected.
danglingOperatorCells :: DynFlags -> IO ()
danglingOperatorCells flags = do
  assertDangling "trailing dot" "." "respond (x) .\n"
  assertDangling "trailing dollar" "$" "f $\n"
  assertDangling "trailing backquoted operator" "`elem`" "x `elem`\n"
  assertNotDangling "leading-operator continuation line" (unlines
    [ "f x"
    , "  . g y"
    ])
  assertNotDangling "trailing-operator continuation line" (unlines
    [ "f x ."
    , "  g y"
    ])
  where
    assertDangling label operatorText source = do
      result <- analyzeCellWithFlags flags checkTemplate source
      case result of
        Left (CellDanglingOperatorFailure _ actualOperatorText) ->
          assertEqual (label ++ " operator text") operatorText actualOperatorText
        other -> fail (label ++ ": expected a dangling-operator rejection, got " ++ show other)
    assertNotDangling label source = do
      result <- analyzeCellWithFlags flags checkTemplate source
      case result of
        Right plan -> case cellPlanItems plan of
          [item] -> assertEqual (label ++ " verdict") KExpr (sbKind (cellAnalysisVerdict item))
          items -> fail (label ++ ": expected exactly one item, got " ++ show (length items))
        Left failure -> fail (label ++ ": expected acceptance, got " ++ renderCellSplitError failure)

prologueTokenBoundaries :: DynFlags -> IO ()
prologueTokenBoundaries flags = do
  let pragma = "{-# LANGUAGE StandaloneDeriving, UndecidableInstances #-}"
      options = "{-# OPTIONS_GHC -Wno-unused-imports #-}"
      ordered input = analyzeOrderedCellWithFlags flags checkTemplate input
        >>= either (fail . renderCellSplitError) pure
      receipts = concatMap cellAnalysisSourceItems . cellPlanItems
      start sourceSpan = (cellStartLine sourceSpan, cellStartColumn sourceSpan)
      action = "answer <- pure (3 :: Int)"
  forM_ [ (pragma ++ " ", [LanguagePragma], (1, length pragma + 2))
        , (options ++ "\n  ", [OptionsGhcPragma], (2,3))
        , ("{-# options -Wno-unused-imports #-} {-# language StandaloneDeriving #-}\n",
            [OptionsGhcPragma, LanguagePragma], (2,1))
        , ("{- before -} " ++ pragma ++ " " ++ options ++ "\n{- 😀 -}\t",
            [LanguagePragma, OptionsGhcPragma], (2,9))
        ] $ \(prefix, kinds, pos) -> do
    plan <- ordered (prefix ++ action)
    assertEqual "pragma token order" kinds
      (map locatedPragmaKind (prologuePragmas (cellPlanPrologue plan)))
    assertEqual "pragma and action ordinals" [0..length kinds]
      (map cellAnalysisSourceOrdinal (receipts plan))
    case cellPlanItems plan of
      [header, item] -> do
        assertEqual "separate prologue" True (cellAnalysisPrologueOnly header)
        assertEqual "action form and authored column" (Just ActionBinding, pos)
          (cellAnalysisBindingForm item, start (cellAnalysisSpan item))
        assertEqual "action retained at original column" (replicate (snd pos - 1) ' ' ++ action)
          (cellStatementSource item)
      other -> fail ("expected pragma and action: " ++ show other)
  forM_ [("{- note -} ", (1,12)), ("{- note\n-} ", (2,4)), (pragma ++ " ", (1, length pragma + 2))]
      $ \(prefix,pos) -> do
    plan <- ordered (prefix ++ "import Data.List\npure ()")
    assertEqual "first material import token" [("import Data.List", pos)]
      [(locatedImportSource item, start (locatedImportSpan item))
      | item <- prologueImports (cellPlanPrologue plan)]
  -- Both the cell checker and the declaration turn emit a module with
  -- column-one imports. Reparse each to check the real declaration layout.
  let declarationInput = pragma ++ " data A = A\nmore = A"
      declarationTemplate = "module Header where\nimport Prelude\n{{CELL_IMPORTS}}\n{{TURN}}\n"
      assertRendered rendered = do
        assertEqual "pragma appears once" 1 (occurrences pragma rendered)
        selected <- templateParserFlags flags rendered >>= either (fail . renderCellSplitError) pure
        case unP Parser.parseModule (initParserState (initParserOpts selected)
            (stringToStringBuffer rendered) (mkRealSrcLoc (mkFastString "<header>") 1 1)) of
          PFailed _ -> fail ("inline declaration did not survive module layout: " ++ rendered)
          POk _ parsed -> assertEqual "rendered declaration token column" [length pragma + 2]
            [srcSpanStartCol loc | decl <- hsmodDecls (unLoc parsed), TyClD{} <- [unLoc decl],
              RealSrcSpan loc _ <- [getLocA decl]]
  mixed <- ordered declarationInput
  assertEqual "inline declaration and following declaration retain separate ordinals" [0,1,2]
    (map cellAnalysisSourceOrdinal (receipts mixed))
  assertEqual "inline data declaration issues its Generic" ["A"]
    (map genericDeclarationTarget (cellPlanGenericDeclarations mixed))
  assertEqual "inline data declaration issues its Display" ["(A)"]
    (map structuralDisplayTargetApplication (cellPlanStructuralDisplayTargets mixed))
  either fail assertRendered (renderCellCheckSource checkTemplate mixed)
  direct <- declarationSourceWithTemplateFlags flags declarationTemplate declarationInput
    >>= either (fail . renderCellSplitError) pure
  either fail assertRendered (renderDeclarationForTemplate declarationTemplate direct)
  malformed <- analyzeOrderedCellWithFlags flags checkTemplate (pragma ++ " answer <-")
  case malformed of
    Left (CellStatementParseFailure bad) ->
      assertEqual "malformed action after pragma" (1, length pragma + 2) (start bad)
    other -> fail ("malformed action swallowed by prologue: " ++ show other)
  late <- analyzeOrderedCellWithFlags flags checkTemplate ("import Data.List\n" ++ pragma ++ " pure ()")
  case late of
    Left (CellPrologueFailure bad _) -> assertEqual "late pragma after import" (2,1) (start bad)
    other -> fail ("late pragma swallowed by import: " ++ show other)

prologuePlans :: DynFlags -> IO ()
prologuePlans flags = do
  prologueTokenBoundaries flags
  let source = unlines
        [ "{-# LANGUAGE NoLambdaCase #-}"
        , "{-# OPTIONS_GHC -Wno-unused-imports #-}"
        , "import qualified Data.Map.Strict as Map"
        , "answer = Map.empty"
        ]
  result <- analyzeCellWithFlags flags checkTemplate source
  case result of
    Left failure -> fail (renderCellSplitError failure)
    Right plan -> do
      let prologue = cellPlanPrologue plan
      assertEqual "pragma kinds"
        [LanguagePragma, OptionsGhcPragma]
        (map locatedPragmaKind (prologuePragmas prologue))
      assertEqual "pragma starts" [1, 2]
        (map (cellStartLine . locatedPragmaSpan) (prologuePragmas prologue))
      assertEqual "import starts" [3]
        (map (cellStartLine . locatedImportSpan) (prologueImports prologue))
      assertEqual "normalized import" ["import qualified Data.Map.Strict as Map"]
        (map locatedImportSource (prologueImports prologue))
      assertEqual "authored alias preserves parsed owner and qualifier"
        [AuthoredSourceImport (mkModuleName "Data.Map.Strict") NoRawPkgQual]
        (map locatedImportIntent (prologueImports prologue))
      case cellPlanItems plan of
        declaration : _ -> do
          assertEqual "prologue plus a declaration is not prologue-only" False
            (cellAnalysisPrologueOnly declaration)
          assertEqual "grouped source ordinals" [0..3]
            (map cellAnalysisSourceOrdinal (cellAnalysisSourceItems declaration))
          let body = cellAnalysisSource declaration
          assertContains "declaration retained" "answer = Map.empty" body
          if "import qualified" `isInfixOf` body
            then fail ("declaration body retained import: " ++ body)
            else pure ()
        [] -> fail "cell plan omitted declaration"
      checked <- either fail pure (renderCellCheckSource checkTemplate plan)
      assertContains "rendered cell pragma" "{-# LANGUAGE NoLambdaCase #-}" checked
      assertContains "rendered cell import" "import qualified Data.Map.Strict as Map" checked
  captured <- analyzeCellWithFlags flags checkTemplate "let alias = retainedValue\n"
  case captured of
    Right plan -> assertEqual "template imports do not become authored demands" []
      (map locatedImportIntent (prologueImports (cellPlanPrologue plan)))
    Left failure -> fail (renderCellSplitError failure)
  packaged <- analyzeCellWithFlags flags checkTemplate (unlines
    [ "{-# LANGUAGE PackageImports #-}"
    , "import qualified \"containers\" Data.Map.Strict as Map"
    , "let answer = Map.empty"
    ])
  case packaged of
    Right plan -> case map locatedImportIntent (prologueImports (cellPlanPrologue plan)) of
      [AuthoredSourceImport owner (RawPkgQual _)] ->
        assertEqual "package qualifier retains parsed module" (mkModuleName "Data.Map.Strict") owner
      other -> fail ("package-qualified authored import lost its intent: " ++ show other)
    Left failure -> fail (renderCellSplitError failure)
  let authoredImports = ["import qualified Data.List as L" ++ show i | i <- [1..24 :: Int]]
  batch <- analyzeCellWithFlags flags checkTemplate (unlines authoredImports)
    >>= either (fail . renderCellSplitError) pure
  let rendering = locatedImportsRendering (prologueImports (cellPlanPrologue batch))
      starts = scanl (+) 0 [length row + 1 | row <- authoredImports]
  assertEqual "import order" (unlines authoredImports) (importRenderingSource rendering)
  assertEqual "ordered import origins"
    [(first,end,AuthoredCurrent) | (first,end) <- zip starts (drop 1 starts)]
    (importRenderingOrigins rendering)
  assertEqual "import source ordinals" [0..length authoredImports-1]
    (map cellAnalysisSourceOrdinal (concatMap cellAnalysisSourceItems (cellPlanItems batch)))
  importOnly <- analyzeCellWithFlags flags checkTemplate "import Data.List\n"
  case importOnly of
    Right (CellSourcePlan { cellPlanItems = [item] }) -> do
      assertEqual "import-only kind" KDecl (sbKind (cellAnalysisVerdict item))
      assertEqual "import-only body" "" (cellAnalysisSource item)
      assertEqual "import-only item is classified as prologue, not a definition" True
        (cellAnalysisPrologueOnly item)
      assertEqual "import-only ordinals" [0]
        (map cellAnalysisSourceOrdinal (cellAnalysisSourceItems item))
    other -> fail ("import-only plan: " ++ show other)
  cpp <- analyzeCellWithFlags flags checkTemplate "{-# LANGUAGE CPP #-}\nvalue = 1\n"
  case cpp of
    Left (CellPrologueFailure sourceSpan _) ->
      assertEqual "CPP location" 1 (cellStartLine sourceSpan)
    other -> fail ("CPP should be rejected with a location: " ++ show other)
  latePragma <- analyzeCellWithFlags flags checkTemplate
    "value = 1\n{-# LANGUAGE ImplicitParams #-}\n"
  case latePragma of
    Left (CellPrologueFailure sourceSpan _) ->
      assertEqual "late pragma location" 2 (cellStartLine sourceSpan)
    other -> fail ("late pragma should be rejected: " ++ show other)
  pragmaOnly <- analyzeCellWithFlags flags checkTemplate "{-# LANGUAGE NoLambdaCase #-}\n"
  case pragmaOnly of
    Right (CellSourcePlan { cellPlanItems = [item] }) -> do
      assertEqual "pragma-only kind" KDecl (sbKind (cellAnalysisVerdict item))
      assertEqual "pragma-only body" "" (cellAnalysisSource item)
      assertEqual "pragma-only item is classified as prologue, not a definition" True
        (cellAnalysisPrologueOnly item)
    other -> fail ("pragma-only plan: " ++ show other)
  pragmaBeforeExpression <- analyzeCellWithFlags flags checkTemplate
    "{-# LANGUAGE OverloadedLabels, OverloadedRecordDot #-}\n1 + 1\n"
  case pragmaBeforeExpression of
    Right (CellSourcePlan { cellPlanItems = [header, item] }) -> do
      assertEqual "leading pragma is a prologue" True (cellAnalysisPrologueOnly header)
      assertEqual "leading pragma preserves the expression" KExpr
        (sbKind (cellAnalysisVerdict item))
      assertEqual "expression source kind" [KExpr]
        (map cellAnalysisSourceKind (cellAnalysisSourceItems item))
    other -> fail ("leading pragma plan: " ++ show other)
  disabled <- analyzeCellWithFlags flags checkTemplate
    "{-# LANGUAGE NoQuasiQuotes #-}\nf = [bash|echo hello|]\n"
  case disabled of
    Left (CellStatementParseFailure sourceSpan) ->
      assertEqual "disabled quasiquote syntax is rejected at its authored line" 2 (cellStartLine sourceSpan)
    Left rejection -> do
      diagnostics <- splitDiagnostics rejection
      case diagnostics of
        Diag (Just ("<cell>", 2, _, 2, _)) DiagError _ : _ -> pure ()
        _ -> fail ("disabled quasiquote lost its authored line: " ++ show diagnostics)
    other -> fail ("NoQuasiQuotes must reject quasiquote syntax: " ++ show other)
  disabledLiteral <- analyzeCellWithFlags flags checkTemplate
    "{-# LANGUAGE NoQuasiQuotes #-}\nf = \"[bash|echo hello|]\"\n"
  case disabledLiteral of
    Right (CellSourcePlan { cellPlanItems = [item] }) ->
      assertEqual "disabled quasiquotes preserve literal text as an ordinary declaration" KDecl
        (sbKind (cellAnalysisVerdict item))
    other -> fail ("NoQuasiQuotes literal plan: " ++ show other)
  let commentedImports = unlines
        [ "-- leading comment"
        , "{- outer {- nested -} -}"
        , "import Data.List"
        , "  ( sort"
        , "  , nub"
        , "  )"
        , "-- between imports"
        , "import qualified Data.Map.Strict as Map"
        , "answer = sort []"
        ]
  commented <- analyzeCellWithFlags flags checkTemplate commentedImports
  case commented of
    Right plan -> do
      assertEqual "commented import count" 2
        (length (prologueImports (cellPlanPrologue plan)))
      let rendered = map locatedImportSource (prologueImports (cellPlanPrologue plan))
      if any ('\n' `elem`) rendered
        then fail ("imports were not single-line: " ++ show rendered)
        else pure ()
      case cellPlanItems plan of
        declaration : _ ->
          assertEqual "commented import source ordinals" [0..2]
            (map cellAnalysisSourceOrdinal (cellAnalysisSourceItems declaration))
        [] -> fail "commented import cell omitted declaration"
    Left failure -> fail ("commented import plan: " ++ renderCellSplitError failure)
  let longImport = unlines
        [ "import Data.List"
        , "  ( sort, nub, intercalate, intersperse, permutations, subsequences"
        , "  , tails, inits, transpose, group, groupBy, sortBy, sortOn"
        , "  , unfoldr, partition, span, break, stripPrefix, isPrefixOf"
        , "  , isSuffixOf, isInfixOf, find, findIndex, findIndices"
        , ")"
        , "answer = sort []"
        ]
  longResult <- analyzeCellWithFlags flags checkTemplate longImport
  case longResult of
    Right plan -> do
      assertEqual "long import count" 1
        (length (prologueImports (cellPlanPrologue plan)))
      case map locatedImportSource (prologueImports (cellPlanPrologue plan)) of
        [rendered] | '\n' `elem` rendered ->
          fail ("long import wrapped: " ++ show rendered)
        [_] -> pure ()
        other -> fail ("unexpected long imports: " ++ show other)
    Left failure -> fail ("long import plan: " ++ renderCellSplitError failure)
  declaration <- declarationSourceWithTemplate checkTemplate commentedImports
  case declaration of
    Right normalized -> do
      assertEqual "turn prologue imports" 2
        (length (prologueImports (declarationPrologue normalized)))
      if "import Data.List" `isInfixOf` declarationBody normalized
        then fail "turn declaration body retained import"
        else pure ()
    Left failure -> fail ("turn declaration source: " ++ renderCellSplitError failure)
  executableComments <- analyzeCellWithFlags flags checkTemplate (unlines
    [ "first <- pure (1 :: Int)"
    , "-- between statements"
    , "{- nested {- comment -} -}"
    , "second <- pure (first + 1)"
    ])
  case executableComments of
    Right plan -> do
      assertEqual "comments do not create expression items" [KBind, KBind]
        (map (sbKind . cellAnalysisVerdict) (cellPlanItems plan))
      assertEqual "statement lines after comments" [1, 4]
        (map (cellStartLine . cellAnalysisSpan) (cellPlanItems plan))
    Left failure -> fail ("executable comments: " ++ renderCellSplitError failure)

split :: DynFlags -> String -> IO [CellSourceItem]
split flags source =
  case splitCellWithFlags flags source of
    Left failure -> fail ("cell split failed: " ++ show failure)
    Right items -> pure items

sourceAt :: Int -> [CellSourceItem] -> IO String
sourceAt index items =
  case drop index items of
    item : _ -> pure (cellSourceText item)
    [] -> fail ("missing cell source item " ++ show index)

assertEqual :: (Eq a, Show a) => String -> a -> a -> IO ()
assertEqual label expected actual =
  unless (expected == actual) $
    fail (label ++ ": expected " ++ show expected ++ ", got " ++ show actual)

assertContains :: String -> String -> String -> IO ()
assertContains label needle haystack =
  unless (needle `isInfixOf` haystack) $
    fail (label ++ ": missing " ++ show needle ++ " in " ++ show haystack)

occurrences :: String -> String -> Int
occurrences needle = length . filter (isPrefixOf needle) . tails
