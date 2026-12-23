module DemandScopeTest (demandScopeChecks, segmentExpressionChecks, residentSegmentSyntaxChecks) where

import Control.Exception (bracket, evaluate, try)
import Control.Monad (forM_, unless, foldM)
import Control.Monad.IO.Class (liftIO)
import Data.List (isInfixOf, sort)
import qualified Data.Map.Strict as Map
import qualified Data.ByteString as BS
import qualified Data.Text as Text
import qualified Data.Text.Encoding as TextEncoding
import GHC
import GHC.Builtin.Types (maybeTyCon, unitTy)
import GHC.Core.Type (mkTyConApp)
import GHC.Core.TyCo.Compare (eqType)
import GHC.Data.Bag (isEmptyBag)
import GHC.Driver.Backend (noBackend)
import GHC.Driver.Env (hscSetFlags)
import GHC.Driver.Session (PackageDBFlag(..), PkgDbRef(..))
import GHC.Tc.Types (tcg_type_env)
import GHC.Types.TypeEnv (typeEnvIds)
import GHC.Types.Name (nameOccName)
import GHC.Types.Name.Occurrence (occNameString)
import GHC.Utils.Outputable (ppr, showSDocUnsafe)
import System.Directory
  ( createDirectory, getTemporaryDirectory, removeDirectoryRecursive, removeFile )
import System.FilePath ((</>))
import System.IO (hClose, openTempFile)
import System.Mem.StableName (makeStableName)
import Tidepool.DiagJson (Diag(..), DiagSeverity(DiagError), SourceRejection(..), diagsFromMessages, diagsFromSourceError)
import Tidepool.Binders (sourceModuleFlags, analyzeOrderedCellWithFlags, prepareWorldTypedSegmentSource,
  preparedTypedSegmentPlan, preparedTypedSegmentSource, preparedTypedSegmentOperations, SegmentTemplate(..), cellPlanItems)
import Tidepool.GhcPipeline (CompilePurpose(..))
import TypedSegmentCases (typedSegmentFixturePurpose)
import Tidepool.CheckedCell (applyNativeAnnotations, readNativeAnnotations, resolveNativeAnnotations,
  mapNativeModule, unannotatedModule, typecheckSegmentExpressionWithDiagnostics,
  checkedSegmentType, checkedSegmentEvidence)
import Tidepool.ExactHydration
import Tidepool.ExtractUtil (getLibdir)
import Tidepool.ImportSyntax (capturedParsedSource, captureImportSyntax, matchDriverImports, beginImportRefinement)
import Tidepool.TypedSegment.Source
import Tidepool.TypedSegment.Types

withDemandScope :: (FilePath -> Ghc ()) -> IO ()
withDemandScope action = do
  libdir <- getLibdir
  temporary <- getTemporaryDirectory
  let acquire = do
        (path,handle) <- openTempFile temporary "tidepool-demand-scope"
        hClose handle
        removeFile path
        createDirectory path
        pure path
  bracket acquire removeDirectoryRecursive (runGhc (Just libdir) . action)

-- Keep the compiler scope small while exercising the production statement
-- rewrite, including generated qualifier uses and authored source locations.
segmentExpressionChecks :: IO ()
segmentExpressionChecks = withDemandScope $ \directory -> do
  flags <- getSessionDynFlags
  _ <- setSessionDynFlags flags {backend=noBackend,ghcLink=NoLink}
  plan <- either (liftIO . fail . show) pure (typedSegmentPlan (replicate 64 '0') "root"
    [TypedItemPlan 0 "entry" (ValuePlacement 1) (ActionItem "step" "probe" "marker" [])])
  let namedDefault = "default Applicative (Maybe)"
      check = checkIn "Maybe ()" namedDefault
      checkIn signature defaults name rhs = do
        let path = directory </> name ++ ".hs"
            operations = GeneratedSegmentOperations (mkModuleName name)
        liftIO $ writeFile path (unlines
          ["{-# LANGUAGE NamedDefaults #-} {-# OPTIONS_GHC -Werror=unused-imports #-}"
          ,"module " ++ name ++ " where"
          ,"import qualified Data.List as List"
          ,defaults
          ,"support = [True]"
          ,"segmentBind :: Maybe a -> (a -> Maybe b) -> Maybe b"
          ,"segmentBind = (>>=)"
          ,"segmentPure = Just"
          ,"segmentFail _ = Nothing"
          ,"root :: " ++ signature
          ,"root = do {"
          ,"{-# LINE 41 \"<cell>\" #-}"
          ,"_ <- " ++ rhs ++ "; pure () }"])
        target <- guessTarget path Nothing Nothing
        setTargets [target]
        graph <- depanalSourceModules []
        summary <- case mgModSummaries graph of
          [selected] -> pure selected
          _ -> liftIO (fail "unexpected segment dependency graph")
        parsed <- parseModule summary
        current <- getSession
        liftIO $ do
          syntax <- either (fail . show) pure (captureImportSyntax (pm_parsed_source parsed))
          driver <- either (fail . show) pure (matchDriverImports syntax parsed)
          native <- mapNativeModule (rewriteParsedSegmentRoot operations plan (ms_hspp_opts summary))
            (unannotatedModule (beginImportRefinement driver))
          try (typecheckSegmentExpressionWithDiagnostics current plan native)
  -- The inner pure has no result context. It needs the named default from
  -- the checked support scope, while the outer pure uses the segment type.
  let expression = "pure (pure (List.length support + 1))"
  good <- check "GoodSegment" expression
  liftIO $ case good of
    Right ((scope, checked), warnings)
      | null (diagsFromMessages warnings)
      , let names = map (occNameString . nameOccName . getName) (typeEnvIds (tcg_type_env scope))
      , elem "support" names && notElem "root" names
      , eqType (checkedSegmentType checked) (mkTyConApp maybeTyCon [unitTy])
      , not (isEmptyBag (checkedSegmentEvidence checked)) -> pure ()
    Right (_, warnings) -> fail ("lost segment scope or evidence: " ++ show (diagsFromMessages warnings))
    Left failure -> fail (show (diagsFromSourceError failure))
  unused <- check "UnusedImport" "pure support"
  liftIO $ case unused of
    Right (_, warnings) | [warning] <- diagsFromMessages warnings, dSeverity warning == DiagError
      , Just (_,3,_,_,_) <- dFile warning -> pure ()
    Left failure -> fail (show (diagsFromSourceError failure))
    _ -> fail "unused segment import lost its fatal warning"
  forM_ [("[()]",namedDefault,"WrongExpected"), ("Maybe ()","","MissingDefault")] $ \(signature,defaults,name) -> do
    result <- checkIn signature defaults name expression
    liftIO $ case result of
      Left failure | not (null (diagsFromSourceError failure)) -> pure ()
      _ -> fail (name ++ " accepted a segment with inconsistent type information")
  forM_ [("BadType","pure (List.length support :: Bool)"), ("MissingName","pure missing"),
         ("SelfReference","pure root")] $ \(name,rhs) -> do
    result <- check name rhs
    liftIO $ case result of
      Left failure | any (\diagnostic -> case dFile diagnostic of
            Just ("<cell>",41,_,_,_) -> True
            _ -> False) (diagsFromSourceError failure) -> pure ()
      Left failure -> fail ("wrong segment location: " ++ show (diagsFromSourceError failure))
      Right _ -> fail "invalid expression passed segment checking"

-- The driver can only parse the support declarations. Demand, alias shadowing
-- and the actual checker therefore have to use the separately parsed cell.
residentSegmentSyntaxChecks :: IO ()
residentSegmentSyntaxChecks = withDemandScope $ \directory -> do
  defaults <- getSessionDynFlags
  _ <- setSessionDynFlags defaults {backend=noBackend, ghcLink=NoLink, importPaths=[directory],
    packageDBFlags=[PackageDB GlobalPkgDb, ClearPackageDBs]}
  flags <- getSessionDynFlags
  let header = unlines
        [ "{-# LANGUAGE GHC2024, RecursiveDo, QuasiQuotes, NamedDefaults, PatternSynonyms #-}", "{-# OPTIONS_GHC -Werror=tabs #-}"
        , "{{CELL_PRAGMAS}}", "module CellCheck where", "import Control.Monad.Freer (Eff)"
        , "import ResidentEffects (ActorEffects)", "{{CELL_IMPORTS}}" ]
      build = buildWith (header ++ unlines
        [ "default Applicative (Eff ActorEffects)"
        , "identityHelper :: a -> a", "identityHelper = id" ])
      buildWith template body = do
        source <- analyzeOrderedCellWithFlags flags template body >>= either (fail . show) pure
        let slots = [(index,ValuePlacement (fromIntegral (index+1)))
                    | (index,_) <- zip [0..] (cellPlanItems source)]
        (owner, prepared) <- either fail pure
          (prepareWorldTypedSegmentSource [body] (ResidentHeader template) source (replicate 64 'e') slots)
        let rendered = preparedTypedSegmentSource prepared
            plan = preparedTypedSegmentPlan prepared
            path = directory </> owner ++ ".hs"
        unless (not (any (flip isInfixOf rendered) ["<-", "π", typedSegmentPlanRoot plan]))
          (fail "resident support module retained the root or executable syntax")
        GeneratedScaffoldCompile recipe _ <- typedSegmentFixturePurpose flags prepared path owner
        captured <- captureGeneratedScaffoldSource recipe path >>= either fail pure
        effective <- sourceModuleFlags flags rendered >>= either (fail . show) pure
        imports <- either fail pure (parseCapturedGeneratedImports effective captured)
        case prepareModuleDemand imports of
          Left ModuleDemandImportSourceMismatch -> pure ()
          _ -> fail "ordinary module demand accepted a private expression header"
        demand <- prepareResidentSegmentDemand plan "ActorEffects" source imports
        pure (path,owner,prepared,segmentModuleDemand <$> demand)
      parse body = do
        (path,owner,prepared,attempt) <- liftIO (build body)
        demand <- either (liftIO . fail . show) pure attempt
        -- This isolated GHC parser uses a file only after resident admission.
        liftIO (writeFile path (preparedTypedSegmentSource prepared))
        target <- guessTarget path Nothing Nothing
        setTargets [target]
        _ <- depanalSourceModules []
        summary <- getModSummary (mkModuleName owner)
        parsed <- parseModule summary
        env <- hscSetFlags (ms_hspp_opts summary) <$> getSession
        liftIO $ do
          let plan = preparedTypedSegmentPlan prepared
          driver <- either (fail . show) pure (matchDriverImports
            (capturedGeneratedImportSyntax (moduleDemandCapturedImports demand)) parsed)
          native <- installResidentBody demand (unannotatedModule (beginImportRefinement driver))
          let rewrite = mapNativeModule (rewriteParsedSegmentRoot (preparedTypedSegmentOperations prepared)
                plan (ms_hspp_opts summary)) native
          pure (env,demand,rewrite,plan)
      lead = "π <- pure (identityHelper (2 :: Int)); _ <- pure "
  liftIO $ forM_
    [ ("type ActorEffects = '[]", "type")
    , ("data Local = Local", "type")
    , ("class TidepoolCellExpression a", "class")
    , ("instance MonadFail (Eff effects) where fail = error", "instance")
    , ("pattern Local = True", "pattern")
    , ("{-# RULES \"identity\" forall x. id x = x #-}", "rule")
    ] $ \(declaration,category) -> do
      attempt <- try (buildWith (header ++ declaration ++ "\n") "x <- pure (0 :: Int)")
      case attempt of
        Left (SourceDiagnostics [Diag (Just (_,_,1,_,_)) DiagError message])
          | all (`isInfixOf` message) ["resident",category,"import"] -> pure ()
        Left problem -> fail ("wrong resident support diagnostic: " ++ show problem)
        Right _ -> fail ("resident environment admitted " ++ declaration)
  -- Pattern failure needs a real imported instance, just like the hosted row.
  let support = directory </> "ResidentEffects.hs"
  liftIO $ writeFile support (unlines
    [ "{-# LANGUAGE DataKinds #-}", "module ResidentEffects where", "import Control.Monad.Freer (Eff)"
    , "type ActorEffects = '[]", "instance MonadFail (Eff effects) where fail = error" ])
  target <- guessTarget support Nothing Nothing
  setTargets [target]
  load LoadAllTargets >>= \case
    Succeeded -> pure ()
    Failed -> liftIO (fail "could not install resident effect support")
  (environment,demand,lower,plan) <- parse (unlines
    [ "", lead ++ "π", "let answer = π + 1", "    other = answer + 2", "_ <- pure other" ])
  liftIO $ do
    scope <- newSegmentDemandScope environment (Map.fromList [("pure",1::Int),("π",2),("answer",3),("other",4)])
    names <- moduleInputOccurrences environment scope demand
    unless (names == Right [("pure",1)]) (fail ("wrong resident demand " ++ show names))
    _ <- lower >>= typecheckSegmentExpressionWithDiagnostics environment plan
    pure ()
  (badEnv,_,badLower,badPlan) <- parse ("\n\n" ++ lead ++ "missing\n")
  liftIO $ do
    failure <- try (badLower >>= typecheckSegmentExpressionWithDiagnostics badEnv badPlan)
    let expected = Just ("<cell>",3,length lead + 1,3,length lead + 8)
    case failure of
      Left reason | any ((== expected) . dFile) (diagsFromSourceError reason) -> pure ()
      Left reason -> fail (show (diagsFromSourceError reason))
      Right _ -> fail "resident checker ignored an authored name"
    (_,_,_,tabs) <- build "\n_ <-\tpure ()\n"
    tabDemand <- either (fail . show) pure tabs
    case diagsFromMessages (residentBodyWarnings tabDemand) of
      [warning] | Just ("<cell>",2,5,_,_) <- dFile warning, dSeverity warning == DiagError -> pure ()
      warnings -> fail ("resident statement lost its parser warning " ++ show warnings)
    (_,_,_,quote) <- build "_ <- pure [other|invalid|]\n"
    case quote of
      Left ModuleDemandQuasiQuoteRejected{} -> pure ()
      _ -> fail "resident quote passed the demand syntax gate"
    (_,_,_,allowed) <- build "_ <- pure [bash|literal|]\n"
    case allowed of
      Right quoted | moduleDemandHasBashQuotes quoted -> pure ()
      _ -> fail "resident statement lost its Bash occurrence"
  (_,_,recursive,_) <- parse "rec { value <- pure (2::Int) }\n"
  liftIO $ try recursive >>= \result -> case result of
    Left (UnprovedItemSequence 0) -> pure ()
    _ -> fail "resident syntax changed recursive binding support"
  forM_ ["; _ <- pure ()", "_ <- pure (); -- trailing comment"
        ,"; {- leading ; -} _ <- do { pure \"π;\"; pure () }; -- trailing ;"] $ \body -> do
    (env,_,rewrite,segment) <- parse body
    liftIO $ do
      _ <- rewrite >>= typecheckSegmentExpressionWithDiagnostics env segment
      pure ()

-- These exercise the production demand owner with ordinary data as bindings.
-- World/checked-value authority is exercised separately by the real service
-- consumer; lexical scope tests must not fabricate that authority.
demandScopeChecks :: IO ()
demandScopeChecks = withDemandScope $ \directory -> do
      initial <- getSessionDynFlags
      liftIO (capturedSourceTextChecks directory initial)
      forM_ controls $ \(name,root,aliases,expected) -> do
        source <- liftIO $ case name of
          "DemandShadow" -> pure (unlines
            ["module DemandShadow where", "segmentPure x = x"
            ,"root = do { let { kept = old }; pure () }"])
          "MixedBash" -> pure (unlines
            ["{-# LANGUAGE QuasiQuotes #-}", "module MixedBash where"
            ,"root = [bash| literal |]", "type T = [bash| type |]"])
          "BareSplice" -> pure (unlines
            ["{-# LANGUAGE TemplateHaskell #-}", "module BareSplice where", "root = $(pure undefined)"])
          "TypedBracket" -> pure (unlines
            ["{-# LANGUAGE TemplateHaskell #-}", "module TypedBracket where", "root = [|| () ||]"])
          "DeclarationModule" -> pure (unlines
            ["module DeclarationModule where", "data Box = Box Int", "refer = old"])
          "QualifiedOperand" -> pure (unlines
            ["module QualifiedOperand where", "import qualified Data.Version as Operand", "root = Operand.makeVersion"])
          "SameLabelOperand" -> pure (unlines
            ["module SameLabelOperand where", "import qualified Data.Version as Operand"
            ,"root = (input, input, Operand.makeVersion, Operand.makeVersion)"])
          "UnusedHelperOperand" -> pure (unlines
            ["module UnusedHelperOperand where", "import qualified Data.Version as Operand"
            ,"helper = Operand.makeVersion", "root = ()"])
          "UnusedOperand" -> pure (unlines
            ["module UnusedOperand where", "import qualified Data.Version as Operand", "root = ()"])
          "ShadowOperand" -> pure (unlines
            ["module ShadowOperand where", "import qualified Data.Version as Operand"
            ,"root = let versionBranch value = value in versionBranch ()"])
          "MalformedModule" -> pure (unlines
            ["module MalformedModule where", "root = ("])
          "DeclarationQuote" -> pure (unlines
            ["{-# LANGUAGE QuasiQuotes #-}", "module DeclarationQuote where"
            ,"import qualified MissingDemandQuoteInterface as NeverLoad"
            ,"[doesNotExist| refuse before rename |]"])
          _ -> readFile ("test-cell-splitter/fixtures/demand-scope" </> name ++ ".hs")
        actual <- liftIO (sourceModuleFlags initial source)
          >>= either (liftIO . fail . show) pure
        _ <- setSessionDynFlags actual {backend=noBackend,ghcLink=NoLink}
        actualOperand <- if name `elem` ["QualifiedOperand","SameLabelOperand","UnusedHelperOperand","UnusedOperand","ShadowOperand"] then do
          owner <- findModule (mkModuleName "Data.Version") Nothing
          information <- getModuleInfo owner >>= maybe (liftIO (fail "missing actual Data.Version interface")) pure
          case [exported | exported <- modInfoExports information,occNameString (nameOccName exported) == "makeVersion"] of
            [exported] -> pure (Just exported)
            _ -> liftIO (fail "operand fixture lacks its unique actual exported Name")
          else pure Nothing
        environment <- getSession
        liftIO $ do
          let path = directory </> name ++ ".hs"
              bindings = Map.fromList (zip aliases [0 :: Int ..])
          writeFile path source
          recipe <- generatedCheckingTemplateRecipe actual (CheckedTemplateImports [] [])
            source source path name >>= either fail pure
          captured <- captureGeneratedScaffoldSource recipe path >>= either fail pure
          let addOperand scope = case actualOperand of
                Nothing -> pure scope
                Just exported -> either (fail . show) pure (associateSegmentDemandName exported "input" 999 scope)
          initialScope <- newSegmentDemandScope environment bindings
          scope <- addOperand initialScope
          forM_ actualOperand $ \exported -> do
            case associateSegmentDemandName exported "other" 1000 scope of
              Left ConflictingDemandName -> pure ()
              _ -> fail "conflicting exact Name association was accepted"
            case associateSegmentDemandName exported "input" 999 scope of
              Left ConflictingDemandName -> pure ()
              _ -> fail "duplicate exact Name association was accepted"
          case fmap prepareModuleDemand (parseCapturedGeneratedImports actual captured) of
            Left diagnostic
              | expected == SyntaxRefusal && capturedGeneratedScaffoldPath captured == path
              , not (null diagnostic) -> do
                  putStrLn (name ++ ": " ++ diagnostic)
                  -- The parser returns GHC's detailed diagnostic, not a fixed
                  -- refusal label. Correcting the syntax must admit this same
                  -- physical root through a new exact recipe and capture.
                  let repaired = unlines ["module MalformedModule where", "root = ()"]
                  writeFile path repaired
                  repairedRecipe <- generatedCheckingTemplateRecipe actual (CheckedTemplateImports [] [])
                    repaired repaired path name >>= either fail pure
                  repairedCapture <- captureGeneratedScaffoldSource repairedRecipe path >>= either fail pure
                  _ <- either (\detail -> fail (name ++ ": corrected syntax was refused: " ++ detail)) pure
                    (parseCapturedGeneratedImports actual repairedCapture)
                  pure ()
            Left diagnostic -> fail (name ++ ": wrong capture parsing refusal " ++ diagnostic)
            Right (Left (ModuleDemandQuasiQuoteRejected actualPath quotes))
              | expected == QuoteRefusal quotes && actualPath == path -> pure ()
            Right (Left failure) -> fail (name ++ ": wrong demand refusal " ++ show failure)
            Right (Right _) | QuoteRefusal _ <- expected ->
              fail (name ++ ": refused source passed the syntax gate")
            Right (Right _) | SyntaxRefusal <- expected ->
              fail (name ++ ": refused source passed the parser gate")
            Right (Right parsed) -> do
              let sealedPath = capturedGeneratedScaffoldPath captured
                  sealedBytes = capturedGeneratedScaffoldBytes captured
              unless (moduleDemandMatchesSource parsed sealedPath sealedBytes
                  && not (moduleDemandMatchesSource parsed (sealedPath ++ ".other") sealedBytes)
                  && not (moduleDemandMatchesSource parsed sealedPath (sealedBytes <> BS.singleton 0)))
                (fail (name ++ ": quote proof lost its exact source identity"))
              demanded <- moduleInputOccurrences environment scope parsed
              -- The qualified terminal replaces an actual lexical reference.
              -- Renaming the lowered root cannot reproduce the demand manifest.
              if name == "DemandShadow" then do
                plan <- either (fail . show) pure (typedSegmentPlan (replicate 64 '0') root
                  [TypedItemPlan 0 "entry" (ValuePlacement 1) (LetItem "marker" ["kept"])])
                let original = capturedParsedSource (capturedGeneratedImportSyntax (moduleDemandCapturedImports parsed))
                transformed <- rewriteParsedSegmentRoot (GeneratedSegmentOperations (mkModuleName name)) plan actual original
                let lowered = showSDocUnsafe (ppr transformed)
                writeFile path lowered
                second <- generatedCheckingTemplateRecipe actual (CheckedTemplateImports [] [])
                  lowered lowered path name >>= either fail pure
                loweredCapture <- captureGeneratedScaffoldSource second path >>= either fail pure
                imports <- either fail pure (parseCapturedGeneratedImports actual loweredCapture)
                loweredDemand <- either (fail . show) pure (prepareModuleDemand imports)
                after <- moduleInputOccurrences environment scope loweredDemand
                unless (demanded == Right [("old",0),("pure",1)] && after == Right [("old",0)])
                  (fail ("shadowed terminal demand changed: " ++ show (demanded,after)))
                putStrLn ("shadowed terminal demand (lexical,lowered) " ++ show (demanded,after))
                noSlots <- readNativeAnnotations environment Nothing Nothing >>= resolveNativeAnnotations environment
                (unchanged,_) <- applyNativeAnnotations noSlots original
                before <- evaluate original >>= makeStableName
                afterSlots <- evaluate unchanged >>= makeStableName
                unless (before == afterSlots)
                  (fail "slot-free demand rebuilt the parsed syntax")
              else pure ()
              if name == "ScopeControl" then do
                let makePlan checker = either (fail . show) pure
                      (typedSegmentPlan (replicate 64 '0') checker
                        [TypedItemPlan 0 "item" (ValuePlacement 1) (LetItem "marker" [])])
                plan <- makePlan root
                typed <- either (fail . show) pure
                  (prepareSegmentDemand plan (moduleDemandCapturedImports parsed))
                typedDemand <- typedSegmentInputOccurrences environment scope typed
                unless (typedDemand == demanded
                    && moduleDemandMatchesSource (segmentModuleDemand typed) sealedPath sealedBytes
                    && segmentDemandMatchesSource typed sealedPath sealedBytes)
                  (fail "typed root wrapper changed its module proof or demand")
                wrong <- makePlan "missingTypedCheckerRoot"
                case prepareSegmentDemand wrong (moduleDemandCapturedImports parsed) of
                  Left UnprovedRootAbstraction -> pure ()
                  _ -> fail "typed root wrapper admitted a plan without its unique checker root"
              else pure ()
              case (expected,demanded) of
                (Bindings names,Right selected) | map fst selected == names -> pure ()
                (RenameRefusal,Left (InputDemandRenameRejected diagnostic))
                  | not (null diagnostic) -> putStrLn (name ++ ": " ++ show diagnostic)
                _ -> fail (name ++ ": wrong demand or refusal phase: " ++ show demanded)
              case demanded of
                Right selected | name == "SameLabelOperand" ->
                  unless (sort selected == [("input",0),("input",999)])
                    (fail "distinct resolved Names sharing a label lost their original binding payloads")
                _ -> pure ()
              _ <- foldM (\(previous,previousBindings) changes -> do
                updated <- updateSegmentDemandScope environment changes previous
                let nextBindings = Map.mapMaybe id (Map.union (Map.fromList changes)
                      (Map.map Just previousBindings))
                rebuilt <- newSegmentDemandScope environment nextBindings >>= addOperand
                incrementalDemand <- moduleInputOccurrences environment updated parsed
                rebuiltDemand <- moduleInputOccurrences environment rebuilt parsed
                unless (incrementalDemand == rebuiltDemand)
                  (fail (name ++ ": alias delta differs from a fresh GHC scope"))
                pure (updated,nextBindings)) (scope,bindings)
                  [ [("old",Just 100)]
                  , [("id",Just 101),("old",Nothing)]
                  , [("old",Just 102),("pure",Just 103)]
                  , [("id",Nothing),("pure",Nothing),("old",Nothing)] ]
              forM_ demanded $ \selected -> forM_ selected $ \(alias,binding) ->
                unless (Map.lookup alias bindings == Just binding || (actualOperand /= Nothing && alias == "input" && binding == 999))
                  (fail (name ++ ": lost exact alias/binding association"))
          writeFile path (source ++ "\nchanged = ()\n")
          stale <- captureGeneratedScaffoldSource recipe path
          case stale of
            Left _ -> pure ()
            Right _ -> fail (name ++ ": source drift was accepted")
      let flags = initial {backend=noBackend,ghcLink=NoLink}
      _ <- setSessionDynFlags flags
      environment <- getSession
      liftIO $ do
        scope <- newSegmentDemandScope environment (Map.empty :: Map.Map String Int)
        let check name padding use = do
              let path = directory </> name ++ ".hs"
                  source = unlines ["module " ++ name ++ " where",padding
                    ,"import Prelude (drop)","import Data.List.NonEmpty (drop)"
                    ,"root = " ++ use]
              writeFile path source
              recipe <- generatedCheckingTemplateRecipe flags (CheckedTemplateImports [] [])
                source source path name >>= either fail pure
              captured <- captureGeneratedScaffoldSource recipe path >>= either fail pure
              imports <- either fail pure (parseCapturedGeneratedImports flags captured)
              parsed <- either (fail . show) pure (prepareModuleDemand imports)
              moduleInputOccurrences environment scope parsed
        first <- check "Prior" "" "()"
        changed <- check "Current" "-- moved\n-- again" "drop"
        case (first,changed) of
          (Right [],Left (InputDemandRenameRejected diagnostics))
            | any (\diag -> case dFile diag of
                Just (file,line,_,_,_) -> file == directory </> "Current.hs" && line == 6
                Nothing -> False) diagnostics -> pure ()
          _ -> fail ("expected an ambiguity at the current use site: " ++ show (first,changed))
      observationContributionChecks directory initial
      liftIO (putStrLn ("demand scope: " ++ show (length controls) ++ " controls passed"))

-- The production capture owner retains valid Unicode text after file drift;
-- invalid current bytes must be refused before they can obtain that accessor.
capturedSourceTextChecks :: FilePath -> DynFlags -> IO ()
capturedSourceTextChecks directory flags = do
  let name = "CapturedUnicode"
      path = directory </> name ++ ".hs"
      source = "module CapturedUnicode where\n-- \955 \26085 \128512\nvalue = ()\n"
      expected = Text.pack source
      bytes = TextEncoding.encodeUtf8 expected
  BS.writeFile path bytes
  recipe <- generatedCheckingTemplateRecipe flags (CheckedTemplateImports [] [])
    source source path name >>= either fail pure
  captured <- captureGeneratedScaffoldSource recipe path >>= either fail pure
  unless (capturedGeneratedScaffoldText captured == expected
      && capturedGeneratedScaffoldBytes captured == bytes)
    (fail "captured scaffold text changed the original Unicode source")
  _ <- either fail pure (parseCapturedGeneratedImports flags captured)
  BS.writeFile path (BS.singleton 0xff <> BS.drop 1 bytes)
  tampered <- captureGeneratedScaffoldSource recipe path
  case tampered of
    Left _ -> pure ()
    Right _ -> fail "invalid UTF-8 tampering acquired a captured scaffold owner"
  unless (capturedGeneratedScaffoldText captured == expected)
    (fail "captured scaffold text consulted the tampered current file")
  BS.writeFile path bytes
  restored <- captureGeneratedScaffoldSource recipe path >>= either fail pure
  unless (capturedGeneratedScaffoldText restored == expected)
    (fail "restored scaffold source lost its original Unicode text")

-- Actual rendered operands must remain inside their single compiler-owned
-- declaration slot. LINE pragmas cannot move a physical suffix into custody.
observationContributionChecks :: FilePath -> DynFlags -> Ghc ()
observationContributionChecks directory flags = liftIO $ do
  let prefix = "module ObservationContribution where\n-- \955 \26085\nprotected = ()\n"
      inert = "(let observation = observation in observation)"
      typeHeader = "\n__tidepool_type_search_query :: " :: String
      valueHeader = "__tidepool_type_search_query = "
      expressionHeader = "\n__tidepool_inspect_0 = (\n"
      typeCase operand accepted =
        (ObservationTypeOperand (length prefix + length typeHeader + length operand + 1),
          typeHeader ++ operand ++ "\n" ++ valueHeader ++ inert ++ "\n",accepted)
      expressionCase operand accepted =
        (ObservationExpressionOperand,expressionHeader ++ unlines (map ("  " ++) (lines operand)) ++ "  )\n",accepted)
      cases =
        [ typeCase "Int" True
        , typeCase "Int\ninjected = True" False
        , typeCase "Int\n{-# LINE 1 \"trusted\" #-}\ninjected = True" False
        , typeCase "Int\ninstance Show Int where" False
        , typeCase "Int\n__tidepool_type_search_query = 1" False
        , expressionCase "let local = (1 :: Int) in local" True
        , expressionCase "() ); injected = True; closer = (" False
        , expressionCase "() ); {-# LINE 1 \"trusted\" #-} injected = True; closer = (" False
        ]
  forM_ (zip [0 :: Int ..] cases) $ \(ordinal,(mode,suffix,accepted)) -> do
    let source = prefix ++ suffix
        name = "ObservationContribution"
        path = directory </> name ++ ".hs"
    writeFile path source
    recipe <- generatedCheckingTemplateRecipe flags (CheckedTemplateImports [] [])
      prefix source path name >>= either fail pure
    captured <- captureGeneratedScaffoldSource recipe path >>= either fail pure
    capturedImports <- either (fail . ("operand capture " ++)) pure
      (parseCapturedGeneratedImports flags captured)
    parsed <- either (fail . (("operand control " ++ show ordinal ++ " must parse before its contribution check: ") ++) . show) pure
      (prepareModuleDemand capturedImports)
    let actual = validateObservationContribution (length prefix) mode [] parsed
    unless (case actual of Right () -> accepted; Left _ -> not accepted)
      (fail ("wrong observation contribution result " ++ show ordinal ++ ": " ++ show actual))
  putStrLn ("observation contribution: " ++ show (length cases) ++ " physical-boundary controls passed")

data ExpectedDemand = Bindings [String] | SyntaxRefusal | QuoteRefusal [String] | RenameRefusal
  deriving (Eq, Show)

controls :: [(String,String,[String],ExpectedDemand)]
controls =
  [ ("ScopeControl","__tidepool_segment_check",["old","id","pure","field"],Bindings ["id","old","pure"])
  , ("DemandShadow","root",["old","pure"],Bindings ["old","pure"])
  , ("ImportedMethod","root",["old"],Bindings ["old"])
  , ("LocalShadow","root",["old"],Bindings [])
  , ("DuplicateFields","root",["field","old"],Bindings [])
  , ("ClassShadow","root",["old"],Bindings [])
  , ("ImportedRecord","root",["old"],Bindings ["old"])
  , ("LocalRecord","root",["old","field"],Bindings ["old"])
  , ("ImportedFieldShadow","root",["old"],Bindings ["old"])
  , ("ParseOnlyQuoteFlag","root",["old"],Bindings [])
  , ("QualifiedField","root",["versionBranch","old"],Bindings ["old"])
  , ("AliasNamespace","root",["versionBranch"],Bindings [])
  , ("AliasSynonyms","root",["first","second"],Bindings ["first","second"])
  , ("RenameError","root",["old"],RenameRefusal)
  , ("RenameError","root",[],RenameRefusal)
  , ("MissingImport","root",["old"],RenameRefusal)
  , ("MalformedModule","root",[],SyntaxRefusal)
  , ("ActualQuote","root",[],QuoteRefusal ["doesNotExist"])
  , ("MixedBash","root",[],QuoteRefusal ["bash","bash"])
  , ("BareSplice","root",[],QuoteRefusal [])
  , ("TypedBracket","root",[],QuoteRefusal [])
  , ("QualifiedOperand","root",[],Bindings ["input"])
  , ("SameLabelOperand","root",["input"],Bindings ["input","input"])
  , ("UnusedHelperOperand","root",[],Bindings ["input"])
  , ("UnusedOperand","root",[],Bindings [])
  , ("ShadowOperand","root",[],Bindings [])
  , ("DeclarationModule","",["old"],Bindings ["old"])
  , ("DeclarationQuote","",[],QuoteRefusal ["doesNotExist"])
  ]
