module DemandScopeTest (demandScopeChecks) where

import Control.Exception (bracket, evaluate)
import Control.Monad (forM_, unless, foldM)
import Control.Monad.IO.Class (liftIO)
import Data.List (sort)
import qualified Data.Map.Strict as Map
import qualified Data.ByteString as BS
import qualified Data.Text as Text
import qualified Data.Text.Encoding as TextEncoding
import GHC
import GHC.Driver.Backend (noBackend)
import GHC.Types.Name (nameOccName)
import GHC.Types.Name.Occurrence (occNameString)
import GHC.Utils.Outputable (ppr, showSDocUnsafe)
import System.Directory
  ( createDirectory, getTemporaryDirectory, removeDirectoryRecursive, removeFile )
import System.FilePath ((</>))
import System.IO (hClose, openTempFile)
import System.Mem.StableName (makeStableName)
import Tidepool.Binders (sourceModuleFlags)
import Tidepool.CheckedCell (applyNativeAnnotations, resolveNativeAnnotations)
import Tidepool.ExactHydration
import Tidepool.ExactScope (ShippedSources(..))
import Tidepool.ExtractUtil (getLibdir)
import Tidepool.ImportSyntax (capturedParsedSource)
import Tidepool.TypedSegment.Source
import Tidepool.TypedSegment.Types

-- These exercise the production demand owner with ordinary data as bindings.
-- World/checked-value authority is exercised separately by the real service
-- consumer; lexical scope tests must not fabricate that authority.
demandScopeChecks :: IO ()
demandScopeChecks = do
  libdir <- getLibdir
  temporary <- getTemporaryDirectory
  let acquire = do
        (path,handle) <- openTempFile temporary "tidepool-demand-scope"
        hClose handle
        removeFile path
        createDirectory path
        pure path
  bracket acquire removeDirectoryRecursive $ \directory ->
    runGhc (Just libdir) $ do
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
              cache <- newDemandImportCache
              empty <- either (fail . show) pure (capturedInterfaceInputs [])
              let probe current = moduleInputOccurrencesWithBash (Just cache) PhysicalSources
                    environment Map.empty empty current parsed
              demanded <- probe scope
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
                noSlots <- resolveNativeAnnotations environment Nothing Nothing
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
                incrementalDemand <- probe updated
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
        cache <- newDemandImportCache
        empty <- either (fail . show) pure (capturedInterfaceInputs [])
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
              offered <- moduleInputOccurrencesWithBash (Just cache) PhysicalSources
                environment Map.empty empty scope parsed
              cold <- moduleInputOccurrences environment scope parsed
              unless (offered == cold) (fail ("moved import diagnostics differ: " ++ show (offered,cold)))
              pure offered
        first <- check "Prior" "" "()"
        changed <- check "Current" "-- moved\n-- again" "drop"
        case (first,changed) of
          (Right [],Left (InputDemandRenameRejected diagnostics)) | not (null diagnostics) -> pure ()
          _ -> fail ("diagnostic control failed: " ++ show (first,changed))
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
