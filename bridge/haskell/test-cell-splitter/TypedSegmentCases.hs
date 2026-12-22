module TypedSegmentCases
  ( typedSegmentRewriteSemantics, typedSegmentNativePreparation, typedSegmentExpressionLowering
  , typedSegmentRecordMetadataProperty, typedSegmentFixturePurpose
  ) where

import Control.Exception (SomeException, bracket, evaluate, fromException, try)
import Control.Concurrent.MVar (readMVar)
import Control.Monad (forM, forM_, unless, void, when)
import Control.Monad.IO.Class (liftIO)
import Data.List (intercalate, isPrefixOf, isInfixOf)
import Data.Maybe (isJust, mapMaybe)
import qualified Data.Text as Text
import qualified Data.Set as Set
import qualified Data.Map.Strict as Map
import GHC
import GHC.Core (bindersOfBinds)
import GHC.Core.InstEnv (instEnvElts)
import GHC.Driver.Session (PackageDBFlag(..), PkgDbRef(..))
import GHC.Driver.Env.Types (HscEnv, hsc_NC, hsc_unit_env)
import GHC.Driver.Backend (noBackend)
import GHC.Iface.Env (allocateGlobalBinder)
import GHC.Data.FastString (fsLit)
import GHC.Unit.Env (ue_units)
import GHC.Unit.Info (PackageName(..))
import GHC.Unit.State (lookupPackageName)
import GHC.Unit.Module (moduleUnit)
import GHC.Unit.Types (unitIdString, unitString, GenUnit(RealUnit), Definite(Definite))
import GHC.Builtin.Types (intTy, doubleTy, boolTy)
import GHC.Core.TyCo.Compare (eqType)
import GHC.Types.Name (getOccString, nameModule_maybe, nameOccName, nameUnique)
import GHC.Types.Name.Cache (NameCache(..), lookupOrigNameCache)
import GHC.Types.Name.Occurrence (OccName)
import GHC.Types.Avail (availNames)
import GHC.Types.TypeEnv (typeEnvIds, typeEnvTyCons)
import GHC.Types.Var (varName)
import GHC.Types.Id (idType)
import GHC.Tc.Types (tcg_type_env)
import GHC.Types.Unique (getKey)
import GHC.Iface.Syntax (IfaceConDecl(..), IfaceConDecls(..), IfaceDecl(..))
import GHC.Types.FieldLabel (FieldSelectors(..), flHasFieldSelector, flSelector)
import GHC.Unit.Module.ModDetails (md_types, md_insts)
import GHC.Unit.Module.ModIface (mi_decls, mi_exports, mi_module)
import GHC.Unit.Home.ModInfo (hm_details, hm_iface, lookupHpt)
import GHC.Driver.Env (hsc_HPT, hscSetFlags)
import GHC.Driver.Main (hscDesugar)
import GHC.Unit.Module.ModGuts (mg_binds)
import qualified GHC.Stg.Syntax as Stg
import GHC.Types.SourceError (SourceError)
import GHC.Types.SrcLoc (noSrcSpan)
import GHC.Tc.Utils.TcType (tcSplitSigmaTy)
import GHC.Utils.Outputable (ppr, showSDocUnsafe)
import System.Directory
  ( createDirectory, createDirectoryIfMissing, getTemporaryDirectory, removeDirectoryRecursive, removeFile )
import System.FilePath ((</>))
import System.IO (hClose, openTempFile)
import Tidepool.Binders
import Tidepool.ExtractUtil (getLibdir, shaHex)
import Tidepool.FinalizedModule (finalizedHomeModInfo)
import Tidepool.DiagJson (Diag(..), DiagSeverity(DiagError), SourceRejection(..), diagsFromSourceError)
import Tidepool.GhcPipeline
import Tidepool.PreparedStg (pmModule, pmBindings, pmOriginalTopNames)
import Tidepool.PackageWitness (PackageImportEvidence(..), PackageImportRoot(..))
import Tidepool.SessionArtifacts
import qualified Tidepool.Session as Session
import Tidepool.CheckedPrefixImports (hydrateCompletedValueAliases, transformCompletedValueAliases, refineParsedDeclarationImports)
import Tidepool.CheckedCell (typecheckNativeModule, unannotatedModule, mapNativeModule,
  typecheckSegmentExpressionWithDiagnostics)
import Tidepool.ImportSyntax (captureImportSyntax, matchDriverImports, beginImportRefinement)
import Tidepool.ExactHydration (ExactIfaceArtifact(..), depanalSourceModules, emptyHydratedInterfaceClosure, retainInstalledInterfaceInputs, captureCompletedInterfaceInputs, hydratedExactEnvironment
  , CheckedTemplateImports(..), captureProtectedTemplateImportsAt, renderProtectedTemplateImports
  , generatedTypedSegmentRecipeWithImportRendering)
import Tidepool.Identity (nameSymbolIdentity)
import Tidepool.ExecutionSchema (SymbolIdentity(..))
import Tidepool.Test.Runner (requiredInput)
import Tidepool.TurnSource (preambleDefaultDeclaration)
import qualified Tidepool.TypedSegment as TypedSegment
import Tidepool.TypedSegment.Source (rewriteParsedSegmentRoot)
import Unsafe.Coerce (unsafeCoerce)

-- Standalone compiler fixtures use the production recipe issuer for their
-- actual generated source, without claiming a World reservation or admission.
typedSegmentFixturePurpose :: DynFlags -> PreparedTypedSegmentSource -> FilePath -> String -> IO CompilePurpose
typedSegmentFixturePurpose flags source path owner = do
  let protected = preparedTypedSegmentTemplate source
      operations = preparedTypedSegmentOperations source
  imports <- either fail pure (captureProtectedTemplateImportsAt "{{CELL_IMPORTS}}" flags protected)
  mapped <- either fail pure (renderProtectedTemplateImports (preparedTypedSegmentLineOffset source) imports)
  scaffold <- generatedTypedSegmentRecipeWithImportRendering operations flags (CheckedTemplateImports [] [])
    mapped protected (preparedTypedSegmentImports source) path owner >>= either fail pure
  pure (GeneratedScaffoldCompile scaffold (TypedSegmentCompile (preparedTypedSegmentPlan source) operations GeneralCompile))

-- Consume an interface actually emitted by the whole-do/typed-batch issuer.
-- This checks the real alias importer without constructing a world or value
-- certificate, and does not establish runtime settlement permission.
typedValueAliasControl :: FilePath -> FilePath -> PreparedPipelineResult -> IO ()
typedValueAliasControl libdir root prepared = do
  captured <- case prProducedSessionInterfaces (pprPipelineResult prepared) of
    value:_ -> pure value
    [] -> fail "typed alias control requires an actual emitted session interface"
  let (owner,_) = Session.capturedSessionInterfaceBody captured
      environment = prHscEnv (pprPipelineResult prepared)
  (_,_,required) <- maybe (fail "typed alias control requires actual package evidence") pure
    (Session.capturedSessionInterfaceEvidence captured)
  session <- maybe (fail "typed alias control requires an actual canonical Val owner") pure
    (Session.parseSessionModule (moduleNameString (moduleName owner)))
  let hydrated = environment
      injectedCapture = captured
  home <- maybe (fail "typed alias control lost its installed owner") pure
    (lookupHpt (hsc_HPT hydrated) (moduleName owner))
  identifier <- case [value | value <- typeEnvIds (md_types (hm_details home)),getOccString value == "identity"
      , varName value `elem` concatMap availNames (mi_exports (hm_iface home))] of
    [value] -> pure value
    _ -> fail "typed alias control requires the actual polymorphic identity export"
  symbol <- maybe (fail "typed alias control export has no external owner") pure
    (nameSymbolIdentity (Text.pack "value") (varName identifier))
  let artifact = ExactIfaceArtifact (unitString (moduleUnit owner)) (moduleNameString (moduleName owner))
        (Session.sessionHiPath (root </> "stage0") session) (shaHex (snd (Session.capturedSessionInterface captured))) required
      requested = [(alias,symbol,artifact) | alias <- ["renamed","synonym","first","id","unK1","keptField"]]
  let empty = emptyHydratedInterfaceClosure
  inputs <- captureCompletedInterfaceInputs hydrated empty [(artifact,injectedCapture)] []
  ownerInputs <- retainInstalledInterfaceInputs hydrated inputs
  aliases <- hydrateCompletedValueAliases requested ownerInputs >>= either fail pure
  let ready = hydratedExactEnvironment ownerInputs
  forM_ [symbol {symbolUnit=Text.pack "different-unit"},symbol {symbolNamespace=Text.pack "var"}] $ \changed -> do
    rejected <- hydrateCompletedValueAliases [("renamed",changed,artifact)] ownerInputs
    case rejected of
      Left _ -> pure ()
      Right _ -> fail "completed value alias accepted a different defining unit or identity namespace"
  let path = root </> "TypedAliasProbe.hs"
  writeFile path (unlines
    ["{-# LANGUAGE NoMonomorphismRestriction, DisambiguateRecordFields #-}","module TypedAliasProbe where"
    ,"import Prelude", "import Data.Bifunctor (first)", "import qualified Prelude as Original"
    ,"import GHC.Generics (K1(..), M1(..))", "import AliasShadowLabels (Label(..))"
    ,"reference = renamed", "other = synonym", "importedShadow = first"
    ,"preludeShadow = id", "selectorShadow = unK1", "labelShadow = keptField"
    ,"qualifiedSelector = GHC.Generics.unK1 (K1 (True :: Bool))"
    ,"preservedLabel = Label { keptField = True }"
    ,"unM1 = (False :: Bool)", "localSelectorProof = unM1"
    ,"qualifiedLocalSelector = GHC.Generics.unK1 (GHC.Generics.unM1 (M1 (K1 (True :: Bool))))"
    ,"qualifiedOriginal = Original.id (True :: Bool)"
    ,"qualifiedFirst = Data.Bifunctor.first Original.not (True, ())"
    ,"shadow = let first = (False :: Bool) in first"])

  runGhc (Just libdir) $ do
    setSession ready
    flags <- getSessionDynFlags
    _ <- setSessionDynFlags flags {backend=noBackend,ghcLink=NoLink}
    target <- guessTarget path Nothing Nothing
    setTargets [target]
    graph <- depanalSourceModules []
    summary <- case [value | value <- mgModSummaries graph,ms_mod_name value == mkModuleName "TypedAliasProbe"] of
      [value] -> pure value
      _ -> liftIO (fail "typed alias control lost its actual source summary")
    parsed <- parseModule summary
    current <- getSession
    syntax <- either (liftIO . fail . show) pure (captureImportSyntax (pm_parsed_source parsed))
    driver <- either (liftIO . fail . show) pure (matchDriverImports syntax parsed)
    declared <- liftIO (refineParsedDeclarationImports current
      (unannotatedModule (beginImportRefinement driver)))
    native <- liftIO (transformCompletedValueAliases aliases current declared)
    checked <- typecheckNativeModule native
    let (checkedEnvironment,_) = tm_internals_ checked
        actual = typeEnvIds (tcg_type_env checkedEnvironment)
        check name expected = case [idType value | value <- actual,getOccString value == name] of
          [found] | eqType found expected -> pure ()
          _ -> fail ("typed alias control changed native type or shadowing: " ++ name)
    liftIO $ do
      check "reference" (idType identifier)
      check "other" (idType identifier)
      check "importedShadow" (idType identifier)
      check "preludeShadow" (idType identifier)
      check "selectorShadow" (idType identifier)
      check "labelShadow" (idType identifier)
      check "qualifiedSelector" boolTy
      check "localSelectorProof" boolTy
      check "qualifiedLocalSelector" boolTy
      check "qualifiedOriginal" boolTy
      check "shadow" boolTy

-- The support module cannot supply the missing action, solver evidence or
-- its desugar diagnostics. Exercise the real item and helper closure together.
typedSegmentExpressionLowering :: IO ()
typedSegmentExpressionLowering = bracket temporary removeDirectoryRecursive $ \root -> do
  libdir <- getLibdir
  runGhc (Just libdir) $ do
    flags <- getSessionDynFlags
    void (setSessionDynFlags flags {backend=noBackend, ghcLink=NoLink, importPaths=[root],
      packageDBFlags=[PackageDB GlobalPkgDb, ClearPackageDBs]})
    forM_ [False,True] $ \incomplete -> do
      let owner = if incomplete then "IncompleteAction" else "CheckedAction"
          path = root </> owner ++ ".hs"
          template = unlines
            [ "{-# LANGUAGE GHC2024 #-}", "{-# OPTIONS_GHC -Werror=incomplete-patterns #-}"
            , "{{CELL_PRAGMAS}}", "module " ++ owner ++ " where"
            , "import Control.Monad.Freer (Eff)", "{{CELL_IMPORTS}}"
            , "instance MonadFail (Eff effects) where fail = error"
            , "{{CELL_DECLS}}", "helper :: Int", "helper = 4"
            , "__tidepool_cell_check :: Eff '[] ()"
            , "__tidepool_cell_check = do { {{CELL_BODY}} ; pure () }" ]
          prefix = "_ <- pure ("
          action = if incomplete then "case helper > 0 of { True -> helper }" else "helper + 1"
      source <- liftIO $ do
        plan <- analyzeOrderedCellWithFlags flags template (prefix ++ action ++ ")\n")
          >>= either (fail . show) pure
        prepared <- either fail pure (prepareTypedSegmentSource (BodyTemplate template) plan
          (replicate 64 'a') [(0,TypedSegment.ValuePlacement 1)])
        writeFile path (preparedTypedSegmentSource prepared)
        pure prepared
      target <- guessTarget path Nothing Nothing
      setTargets [target]
      void (depanal [] False)
      summary <- getModSummary (mkModuleName owner)
      parsed <- parseModule summary
      env <- hscSetFlags (ms_hspp_opts summary) <$> getSession
      liftIO $ do
        let plan = preparedTypedSegmentPlan source
            rootName = TypedSegment.typedSegmentPlanRoot plan
        syntax <- either (fail . show) pure (captureImportSyntax (pm_parsed_source parsed))
        driver <- either (fail . show) pure (matchDriverImports syntax parsed)
        native <- mapNativeModule (rewriteParsedSegmentRoot (preparedTypedSegmentOperations source)
          plan (ms_hspp_opts summary)) (unannotatedModule (beginImportRefinement driver))
        ((scope,expression),_) <- typecheckSegmentExpressionWithDiagnostics env plan native
        when (rootName `elem` map getOccString (typeEnvIds (tcg_type_env scope)))
          (fail "expression lowering retained a module checker binding")
        result <- try (TypedSegment.captureTypedExpression env expression)
        case (incomplete,result) of
          (True, Left failure) -> do
            let diagnostics = diagsFromSourceError failure
                start = length prefix + 1
                authored = Just ("<cell>",1,start,1,start + length action)
            unless (map (\d -> (dFile d, dSeverity d)) diagnostics == [(authored,DiagError)])
              (fail ("missing desugar error at the authored source: " ++ show diagnostics))
          (True, Right _) -> fail "expression lowering lost a fatal pattern warning"
          (False, Left failure) -> fail (show (diagsFromSourceError failure))
          (False, Right pending) -> do
            assertTypedSegmentItemRootsRegistered env pending
            unless ("helper" `elem` map getOccString (TypedSegment.pendingSegmentSupportRoots pending))
              (fail "the action lost its reference to the real helper")
            closed <- TypedSegment.closeTypedSegment env [] pending
            support <- hscDesugar env summary scope
            (segment,installed) <- TypedSegment.installTypedSegmentRoots env closed support
            let roots = bindersOfBinds (TypedSegment.typedSegmentRoots segment)
                names = map varName (bindersOfBinds (mg_binds installed))
            unless (TypedSegment.typedSegmentOwner segment == ms_mod summary
                && length roots == 4 && all ((`elem` names) . varName) roots
                && all ((/= rootName) . getOccString) names)
              (fail "the expression did not install one item and its three native ABI roots")

-- The owning selector performs the actual whole-source frontend, typed
-- extraction, real thin-interface hydration, simplify and prepared STG.
-- Execution of those item roots belongs to the runtime semantic suite.
typedSegmentNativePreparation :: IO ()
typedSegmentNativePreparation = bracket temporary removeDirectoryRecursive $ \root -> do
  effects <- requiredInput "TIDEPOOL_TEST_EFFECTS_DIR"
  prelude <- requiredInput "TIDEPOOL_PRELUDE_DIR"
  libdir <- getLibdir
  flags <- runGhc (Just libdir) getSessionDynFlags
  writeFile (root </> "AliasShadowLabels.hs") (unlines
    ["{-# LANGUAGE NoFieldSelectors #-}", "module AliasShadowLabels where"
    ,"data Label = Label { keptField :: Bool }"])
  let shadowDirectory = root </> "Tidepool" </> "Internal"
  createDirectoryIfMissing True shadowDirectory
  -- A package-qualified compiler import must not inspect or compile this source.
  writeFile (shadowDirectory </> "Resume.hs") "invalid authored home source shadow\n"
  let fixtures = "test-cell-splitter/fixtures/typed-segment-native"
      includes = [root, fixtures, effects, prelude]
  withResidentPipelineSelectedRequests includes $ \runRequest ->
    forM_ (zip [0 :: Int ..] preparationCases) $ \(index, (name, expected)) -> do
      fixtureBody <- case name of
        "world-default" -> pure "import qualified Data.Proxy as TidepoolExpression\npure (3 :: Int)\n(4 :: Int)\n"
        "world-shadow" -> do
          shipped <- readFile (prelude </> "Tidepool/Internal/CellExpression.hs")
          writeFile (shadowDirectory </> "CellExpression.hs") (shipped ++ "\n-- shadow\n")
          pure "(1 :: Int)\n"
        "world-bind" -> pure "_ <- pure ()\nanswer <- pure (4 :: Int)\nlet next = answer + 1\n"
        "world-overlap" -> pure "import qualified Data.Proxy as TidepoolExpression\nerror \"ambiguous\"\n"
        "world-io" -> pure "(pure () :: IO ())\n"
        "world-wrong" -> pure "otherRow\n"
        "live-checker" -> pure "_ <- invokeChecker (4 :: Int)\n"
        "observed-checker" -> pure "(Proxy :: Proxy (TidepoolCellPure Int))\n"
        _ -> readFile (fixtures </> name ++ ".hs")
      let body = (if name == "let-poly" then "import AliasShadowLabels\n" else "") ++ fixtureBody
      helpers <- case name of
        "template-helper-use" -> readFile (fixtures </> "template-helper-definitions.hs")
        "live-checker" -> pure "invokeChecker :: Int -> Eff '[] ()\ninvokeChecker = __tidepoolCellExpression"
        _ -> pure ""
      let world = "world-" `isPrefixOf` name
          template = preparationTemplateWithChecker world ("TypedPrepared" ++ show index) helpers
      wholePlan <- analyzeOrderedCellWithFlags flags template body >>= either (fail . show) pure
      sourcePlan <- fixtureExecutableSegment name wholePlan
      let slots = [(ordinal, case sbKind (cellAnalysisVerdict item) of
                    KExpr -> TypedSegment.ExpressionPlacement
                    _ -> TypedSegment.ValuePlacement (fromIntegral (index * 100 + ordinal + 1)))
            | (ordinal, item) <- zip [0 ..] (cellPlanItems sourcePlan)]
      source <- either fail pure (prepareTypedSegmentSource (if world then ResidentHeader template else BodyTemplate template) sourcePlan (replicate 64 'c') slots)
      unless (preparedSegmentUsesWorldEnvironment source == world &&
          ("import qualified Tidepool.Internal.CellExpression as " `isInfixOf` preparedTypedSegmentTemplate source)
            == (world && name /= "world-bind")) (fail (name ++ ": checker selection"))
      let path = root </> "TypedPrepared" ++ show index ++ ".hs"
          plan = preparedTypedSegmentPlan source
          prepare packageSource sources environment admissions segment = do
            batch <- prepareTypedSegmentSessionBindings packageSource sources environment admissions segment
              (root </> "stage" ++ show index)
            pure (typedSegmentSessionEnvironment batch, typedSegmentSessionGlobals batch,
              typedSegmentSessionInterfaces batch)
      writeFile path (preparedTypedSegmentSource source)
      purpose <- typedSegmentFixturePurpose flags source path ("TypedPrepared" ++ show index)
      result <- try (runRequest (pure ()) $ \compiler -> compiler
        (WithTypedSegmentPreparation prepare (PreparedSegmentProducts plan Nothing))
        mempty purpose Nothing path includes Nothing)
          :: IO (Either SomeException PreparedSegmentProductsResult)
      case (expected, result) of
        (PrepareAccepted, Right products) -> do
          let prepared = preparedSegmentProducts products
              environment = prHscEnv (pprPipelineResult prepared)
          when (name == "let-poly") (typedValueAliasControl libdir root prepared)
          selected <- maybe (fail (name ++ ": pinned resume package is absent")) pure
            (lookupPackageName (ue_units (hsc_unit_env environment)) (PackageName (fsLit "tidepool-resume")))
          let roots = concatMap packageInterfaces (Map.elems (pprPackageImports prepared))
          unless (any (\root -> packageModule root == "Tidepool.Internal.Resume"
              && packageUnit root == unitIdString selected) roots
              && all (\modul -> moduleName (pmModule modul) /= mkModuleName "Tidepool.Internal.Resume"
                || moduleUnit (pmModule modul) == RealUnit (Definite selected)) (pprModules prepared))
            (fail (name ++ ": compiler support escaped its exact external package unit"))
          let segment = preparedSegmentCaptures products
          forM_ (TypedSegment.typedSegmentItems segment) $ \item ->
            case TypedSegment.plannedItemPlacement (TypedSegment.typedItemPlan item) of
              TypedSegment.ExpressionPlacement -> unless
                  (null (TypedSegment.typedItemCaptures item)
                    && TypedSegment.plannedItemGeneration (TypedSegment.typedItemPlan item) == Nothing)
                (fail (name ++ ": expression retained a capture or generation"))
              TypedSegment.ValuePlacement _ -> pure ()
          let issued = bindersOfBinds (TypedSegment.typedSegmentRoots segment)
              owner = TypedSegment.typedSegmentOwner segment
          when (name `elem` ["bare-bottom", "observed-checker"] && not (null issued))
            (fail "a bare pure observation retained executable or ABI roots")
          when (name `elem` ["wildcard-action", "bang-wildcard-action", "refutable-failure"]
              && null (mapMaybe TypedSegment.typedItemRoot (TypedSegment.typedSegmentItems segment)))
            (fail (name ++ ": ignored result dropped an action or pattern match"))
          unless (all ((== Just owner) . nameModule_maybe . varName) issued)
            (fail (name ++ ": an issued item/ABI root lacks its actual module owner"))
          target <- case [modul | modul <- pprModules (preparedSegmentProducts products), pmModule modul == owner] of
            [modul] -> pure modul
            _ -> fail (name ++ ": actual prepared target module is absent or ambiguous")
          let emitted = Set.fromList [varName identifier
                | (Stg.StgTopLifted binding, _) <- pmBindings target
                , identifier <- case binding of
                    Stg.StgNonRec identifier _ -> [identifier]
                    Stg.StgRec bindings -> map fst bindings]
          finalized <- maybe (fail (name ++ ": missing finalized driver")) pure
            (Map.lookup (moduleName owner) (pprFinalizedModules prepared))
          let details = hm_details (finalizedHomeModInfo finalized)
              instances = instEnvElts (md_insts details)
              classes = typeEnvTyCons (md_types details)
              live = name `elem` ["live-checker", "observed-checker"]
          unless (length instances == (if live then 4 else 0)
              && length classes == (if live then 2 else 0)
              && ("__tidepoolCellExpression" `elem` map getOccString (Set.toList emitted)) == live)
            (fail (name ++ ": finalized checker instances disagree with the live Core or observation type: "
              ++ show (map getOccString (Set.toList emitted))))
          forM_ issued $ \identifier -> unless
              (varName identifier `Set.member` pmOriginalTopNames target
                && varName identifier `Set.member` emitted)
            (fail (name ++ ": an actual issued item/ABI entry was lost during prepared lowering"))
          -- Generalization/defaulting controls look at the GHC-issued value
          -- type, never a type moved from the enclosing action's quantifiers.
          let captures = concatMap TypedSegment.typedItemCaptures
                (TypedSegment.typedSegmentItems (preparedSegmentCaptures products))
              capture binder = case [TypedSegment.typedCaptureType value | value <- captures
                  , getOccString (TypedSegment.typedCaptureIdentifier value) == binder] of
                [value] -> pure value
                _ -> fail (name ++ ": missing unique semantic witness " ++ binder)
          case name of
            "world-default" -> unless
              (mapMaybe (fmap TypedSegment.typedObservationLift . TypedSegment.typedItemObservation)
                (TypedSegment.typedSegmentItems segment) == [TypedSegment.EffectfulObservation,TypedSegment.PureObservation])
              (fail "World checker lost named effect defaulting or pure discard")
            "numeric-action-mr" -> capture "number" >>= assertInt name
            "numeric-action-nomr" -> capture "number" >>= assertInt name
            "read-later" -> capture "number" >>= assertInt name
            "template-helper-use" -> do
              capture "replyValue" >>= assertInt name
              capture "recursiveValue" >>= assertInt name
              capture "integerStep" >>= assertInt name
              double <- capture "doubleStep"
              unless (eqType double doubleTy) (fail "template helper lost its independent Double instantiation")
            "num-scalar-nomr" -> do
              ty <- capture "number"
              let (variables, predicates, _) = tcSplitSigmaTy ty
              unless (not (null variables) && not (null predicates) && isClosureType ty)
                (fail "numeric let lost its genuine dictionary-taking value sigma")
            _ -> pure ()
        (PrepareTypedRefusal, Left exception)
          | Just (SourceDiagnostics diagnostics) <- fromException exception ->
              unless (any (\diagnostic -> isJust (dFile diagnostic)
                  && "unresolved" `isInfixOf` dMessage diagnostic
                  && "concrete type annotation" `isInfixOf` dMessage diagnostic) diagnostics)
                (fail (name ++ ": unresolved authored type lost its location or guidance"))
          | Just failure <- fromException exception, captureRefusal failure -> pure ()
        (PrepareCheckerRefusal, Left exception)
          | Just TypedSegment.UnprovedSegmentOperations <- fromException exception -> pure ()
        (PrepareSourceRefusal, Left exception)
          | Just sourceError <- fromException exception -> do
              let diagnostics = diagsFromSourceError (sourceError :: SourceError)
                  expectedMessage = case name of
                    "world-overlap" ->
                      ["Overlapping instances for Tidepool.Internal.CellExpression.TidepoolCellExpression"
                      ,"TidepoolExpressionX.__tidepoolCellExpression"
                      ,"The choice depends on the instantiation of"]
                    "world-io" -> ["native IO actions cannot run in notebook cells"]
                    _ -> []
              unless (any (\diagnostic -> all (\part -> part `isInfixOf` dMessage diagnostic) expectedMessage) diagnostics)
                (fail (name ++ ": unexpected GHC source refusal: " ++ show diagnostics))
        (_, Left exception) -> fail (name ++ ": unexpected compiler failure " ++ show exception)
        (_, Right _) -> fail (name ++ ": expected compiler refusal was accepted")
  putStrLn ("native typed preparation: " ++ show (length preparationCases) ++ " fixture requests")
  where
    assertInt name ty = unless (eqType ty intTy) (fail (name ++ ": actual capture is not Int"))
    captureRefusal failure = case (failure :: TypedSegment.TypedSegmentFailure) of
      TypedSegment.UnresolvedItemType _ -> True
      TypedSegment.OpenCaptureType _ _ -> True
      TypedSegment.OpenItemCore _ _ -> True
      _ -> False

-- Exercise finalized record metadata through the same resident pipeline used
-- to prepare executable cells. Selectors are interface metadata even when the
-- cell never uses them; they must retain their exact Name and Id without
-- becoming lexical exports.
typedSegmentRecordMetadataProperty :: IO ()
typedSegmentRecordMetadataProperty = bracket temporary removeDirectoryRecursive $ \root -> do
  effects <- requiredInput "TIDEPOOL_TEST_EFFECTS_DIR"
  prelude <- requiredInput "TIDEPOOL_PRELUDE_DIR"
  libdir <- getLibdir
  flags <- runGhc (Just libdir) getSessionDynFlags
  let fixtures = "test-cell-splitter/fixtures/typed-segment-native"
      includes = [root, fixtures, effects, prelude]
  withResidentPipelineSelectedRequests includes $ \runRequest ->
    forM_ recordMetadataCases $ \(index, shape, used, generic) -> do
      let owner = "TypedRecordMetadata" ++ show index
          (declarations, selectors, useExpression) = recordMetadataSource index shape generic
          template = metadataTemplate generic
            (metadataPragmas index shape generic (preparationTemplateWithHelpers owner declarations))
          body = if used
            then "selected <- pure (" ++ useExpression ++ ")\n"
            else "pure (0 :: Int)\n"
      wholePlan <- analyzeOrderedCellWithFlags flags template body >>= either (fail . show) pure
      sourcePlan <- fixtureExecutableSegment owner wholePlan
      let slots = [(ordinal, case sbKind (cellAnalysisVerdict item) of
                    KExpr -> TypedSegment.ExpressionPlacement
                    _ -> TypedSegment.ValuePlacement (fromIntegral (index * 10 + ordinal + 1)))
            | (ordinal, item) <- zip [0 ..] (cellPlanItems sourcePlan)]
      source <- either fail pure
        (prepareTypedSegmentSource (BodyTemplate template) sourcePlan (replicate 64 'a') slots)
      let path = root </> owner ++ ".hs"
          plan = preparedTypedSegmentPlan source
          prepare packageSource sources environment admissions segment = do
            assertTypedSegmentItemRootsRegistered environment segment
            batch <- prepareTypedSegmentSessionBindings packageSource sources environment admissions segment
              (root </> "metadata-stage" ++ show index)
            pure (typedSegmentSessionEnvironment batch, typedSegmentSessionGlobals batch,
              typedSegmentSessionInterfaces batch)
      writeFile path (preparedTypedSegmentSource source)
      purpose <- typedSegmentFixturePurpose flags source path owner
      products <- runRequest (pure ()) (\compiler -> compiler
        (WithTypedSegmentPreparation prepare (PreparedSegmentProducts plan Nothing))
        mempty purpose
        Nothing path includes Nothing)
      let prepared = preparedSegmentProducts products
          segment = preparedSegmentCaptures products
          issued = bindersOfBinds (TypedSegment.typedSegmentRoots segment)
      finalized <- maybe (fail (owner ++ ": actual finalized home module is absent")) pure
        (Map.lookup (mkModuleName owner) (pprFinalizedModules prepared))
      let home = finalizedHomeModInfo finalized
          interface = hm_iface home
          details = hm_details home
          moduleOwner = mi_module interface
          selectorIds = [identifier | identifier <- typeEnvIds (md_types details)
            , elem (getOccString (varName identifier)) selectors]
          selectorNames = map varName selectorIds
          ifaceSelectorNames = [ifName declaration
            | (_, declaration@IfaceId{}) <- mi_decls interface
            , elem (getOccString (ifName declaration)) selectors]
          ifaceIdNames = [ifName declaration
            | (_, declaration@IfaceId{}) <- mi_decls interface]
          patternSynSupportNames = concat
            [ fst (ifPatMatcher declaration)
                : maybe [] ((: []) . fst) (ifPatBuilder declaration)
            | (_, declaration@IfacePatSyn{}) <- mi_decls interface]
          ifacePatternFields = [getOccString (flSelector field)
            | (_, declaration@IfacePatSyn{}) <- mi_decls interface
            , field <- ifFieldLabels declaration]
          ifaceDataFields = concat
            [ map flSelector fields
            | (_, declaration@IfaceData{}) <- mi_decls interface
            , fields <- case ifCons declaration of
                IfAbstractTyCon -> []
                IfDataTyCon _ constructors -> map ifConFields constructors
                IfNewTyCon constructor -> [ifConFields constructor]
            ]
          noFieldSelectorFlags = [flHasFieldSelector field
            | (_, declaration@IfaceData{}) <- mi_decls interface
            , fields <- case ifCons declaration of
                IfAbstractTyCon -> []
                IfDataTyCon _ constructors -> map ifConFields constructors
                IfNewTyCon constructor -> [ifConFields constructor]
            , field <- fields
            , elem (getOccString (flSelector field)) selectors]
          actualFieldOwners =
            [ (getOccString (ifName declaration), getOccString (flSelector field))
            | (_, declaration@IfaceData{}) <- mi_decls interface
            , fields <- case ifCons declaration of
                IfAbstractTyCon -> []
                IfDataTyCon _ constructors -> map ifConFields constructors
                IfNewTyCon constructor -> [ifConFields constructor]
            , field <- fields]
            ++ [ (getOccString (ifName declaration), getOccString (flSelector field))
               | (_, declaration@IfacePatSyn{}) <- mi_decls interface
               , field <- ifFieldLabels declaration]
          ifaceRecordFields = ifaceDataFields
            ++ [flSelector field
              | (_, declaration@IfacePatSyn{}) <- mi_decls interface
              , field <- ifFieldLabels declaration]
          exportedNames = concatMap availNames (mi_exports interface)
          exportedIdentities = map publishedNameIdentity exportedNames
          issuedIdentities = map (publishedNameIdentity . varName) issued
          finalizedIdNames = map varName (typeEnvIds (md_types details))
          expectedCounts = Map.fromListWith (+) [(selector, 1 :: Int) | selector <- selectors]
          actualCounts = Map.fromListWith (+) [(getOccString name, 1 :: Int) | name <- selectorNames]
          expectedPatternFields = case shape of
            MetadataPatternSynonym -> selectors
            _ -> []
          actualPatternCounts = Map.fromListWith (+) [(field, 1 :: Int) | field <- ifacePatternFields]
          expectedPatternCounts = Map.fromListWith (+) [(field, 1 :: Int) | field <- expectedPatternFields]
          expectedFieldOwners = metadataFieldOwners index shape selectors
          actualFieldOwnerCounts = Map.fromListWith (+) [(identity, 1 :: Int) | identity <- actualFieldOwners]
          expectedFieldOwnerCounts = Map.fromListWith (+) [(identity, 1 :: Int) | identity <- expectedFieldOwners]
      unless (moduleNameString (moduleName moduleOwner) == owner)
        (fail (owner ++ ": finalized interface has another module identity"))
      unless (actualCounts == expectedCounts)
        (fail (owner ++ ": finalized type environment lost selector Ids: "
          ++ show (expectedCounts, actualCounts)))
      unless (Set.size (Set.fromList selectorNames) == length selectors)
        (fail (owner ++ ": distinct generated fields collapsed to one selector Name"))
      unless (Set.fromList ifaceSelectorNames == Set.fromList selectorNames)
        (fail (owner ++ ": finalized IfaceId declarations do not match selector Id Names"))
      unless (Set.fromList ifaceRecordFields == Set.fromList selectorNames)
        (fail (owner ++ ": finalized field metadata does not name the retained selector Ids"))
      unless (actualFieldOwnerCounts == expectedFieldOwnerCounts)
        (fail (owner ++ ": finalized fields have another generated parent type identity"))
      unless (actualPatternCounts == expectedPatternCounts)
        (fail (owner ++ ": finalized pattern-synonym field metadata differs from its source declaration"))
      when (shape == MetadataPatternSynonym) $
        unless (length patternSynSupportNames == 2
            && all (\name -> Set.member name (Set.fromList ifaceIdNames)) patternSynSupportNames
            && all ((== Just moduleOwner) . nameModule_maybe) patternSynSupportNames)
          (fail (owner ++ ": finalized pattern synonym lost its explicit matcher or builder Id"))
      when (shape == MetadataNoFieldSelectors) $
        unless (noFieldSelectorFlags == [NoFieldSelectors])
          (fail (owner ++ ": finalized field metadata lost the NoFieldSelectors source flag"))
      unless (all ((== Just moduleOwner) . nameModule_maybe) selectorNames)
        (fail (owner ++ ": a selector Id lost its generated module owner"))
      unless (all (\name -> notElem name exportedNames) selectorNames)
        (fail (owner ++ ": record selectors became lexical module exports"))
      unless (all (`elem` ifaceIdNames) exportedNames)
        (fail (owner ++ ": a finalized export lacks its exact finalized IfaceId Name"))
      unless (all (`elem` finalizedIdNames) exportedNames)
        (fail (owner ++ ": a finalized export lacks its exact finalized md_types Id Name"
          ++ "\n  issued roots:\n    " ++ renderNameList (map varName issued)
          ++ "\n  finalized exports:\n    " ++ renderNameList exportedNames
          ++ "\n  finalized IfaceIds:\n    " ++ renderNameList ifaceIdNames
          ++ "\n  finalized md_types Ids:\n    " ++ renderNameList finalizedIdNames))
      unless (Set.size (Set.fromList exportedIdentities) == length exportedIdentities
            && Set.size (Set.fromList issuedIdentities) == length issuedIdentities
            && length exportedIdentities == length issuedIdentities
            && Set.fromList exportedIdentities == Set.fromList issuedIdentities)
        (fail (owner ++ ": finalized exports differ from actual issued typed-segment roots"
          ++ "\n  finalized owner: " ++ renderModuleIdentity moduleOwner
          ++ "\n  finalized exports:\n    "
          ++ intercalate "\n    " (map renderPublishedNameIdentity exportedNames)
          ++ "\n  issued root Ids:\n    "
          ++ intercalate "\n    " (map (renderPublishedNameIdentity . varName) issued)))
  putStrLn ("typed record metadata: " ++ show (length recordMetadataCases)
    ++ " serial generated requests; record/newtype/multi-constructor, used/unused, "
    ++ "Generic/no-Generic, NoFieldSelectors, existential fields, duplicate selector "
    ++ "occurrences, and used/unused record pattern synonyms passed")

data MetadataShape
  = MetadataRecord
  | MetadataNewtype
  | MetadataMultipleConstructors
  | MetadataNoFieldSelectors
  | MetadataExistential
  | MetadataPatternSynonym
  deriving (Eq)

recordMetadataCases :: [(Int, MetadataShape, Bool, Bool)]
recordMetadataCases =
  [ (index, shape, used, generic)
  | (index, (shape, used, generic)) <- zip [0 :: Int ..]
      ([(shape, used, generic)
       | shape <- [MetadataRecord, MetadataNewtype, MetadataMultipleConstructors]
       , used <- [False, True]
       , generic <- [False, True]]
       ++ [ (MetadataNoFieldSelectors, False, False)
          , (MetadataExistential, False, False)
          , (MetadataPatternSynonym, False, False)
          , (MetadataPatternSynonym, True, False)
          ]) ]

recordMetadataSource :: Int -> MetadataShape -> Bool -> (String, [String], String)
recordMetadataSource index shape generic =
  (declarations ++ duplicateOwners, selectors, firstUse)
  where
    suffix = show index
    typeName = "MetadataType" ++ suffix
    constructor = "MetadataConstructor" ++ suffix
    firstField = "metadataField" ++ suffix
    secondField = "metadataOtherField" ++ suffix
    patternBase = "MetadataPatternBase" ++ suffix
    patternName = "MetadataPattern" ++ suffix
    patternField = "metadataPatternField" ++ suffix
    derivingClause = if generic then " deriving (G.Generic)" else ""
    (declarations, coreSelectors, firstUse) = case shape of
      MetadataRecord ->
        ("data " ++ typeName ++ " = " ++ constructor ++ " { " ++ firstField
          ++ " :: Int }" ++ derivingClause ++ "\n", [firstField],
          firstField ++ " (" ++ constructor ++ " (1 :: Int))")
      MetadataNewtype ->
        ("newtype " ++ typeName ++ " = " ++ constructor ++ " { " ++ firstField
          ++ " :: Int }" ++ derivingClause ++ "\n", [firstField],
          firstField ++ " (" ++ constructor ++ " (1 :: Int))")
      MetadataMultipleConstructors ->
        ("data " ++ typeName ++ " = " ++ constructor ++ " { " ++ firstField
          ++ " :: Int } | MetadataOtherConstructor" ++ suffix ++ " { " ++ secondField
          ++ " :: Bool }" ++ derivingClause ++ "\n", [firstField, secondField],
          firstField ++ " (" ++ constructor ++ " (1 :: Int))")
      MetadataNoFieldSelectors ->
        ("data " ++ typeName ++ " = " ++ constructor ++ " { " ++ firstField
          ++ " :: Int }\n", [firstField], "")
      MetadataExistential ->
        ("data " ++ typeName ++ " where\n  " ++ constructor
          ++ " :: forall hidden. { " ++ firstField ++ " :: hidden } -> " ++ typeName ++ "\n",
          [firstField], "")
      MetadataPatternSynonym ->
        ("data " ++ patternBase ++ " = " ++ patternBase ++ " Int\n"
          ++ "pattern " ++ patternName ++ " { " ++ patternField ++ " } = "
          ++ patternBase ++ " " ++ patternField ++ "\n",
          [patternField], patternField ++ " (" ++ patternName ++ " (1 :: Int))")
    -- The final generated point checks that equal selector occurrences owned
    -- by separate record types remain two distinct interface Ids.
    duplicateOwners
      | index == 11 = unlines
          [ "data DuplicateMetadataLeft = DuplicateMetadataLeft { duplicateMetadataField :: Int }"
          , "data DuplicateMetadataRight = DuplicateMetadataRight { duplicateMetadataField :: Bool }"
          ]
      | otherwise = ""
    selectors
      | index == 11 = coreSelectors ++ ["duplicateMetadataField", "duplicateMetadataField"]
      | otherwise = coreSelectors

metadataPragmas :: Int -> MetadataShape -> Bool -> String -> String
metadataPragmas index shape generic template = case lines template of
  first : rest -> unlines (first : map pragma extensions ++ rest)
  [] -> template
  where
    extensions =
      (if index == 11 then ["DuplicateRecordFields"] else [])
      ++ (if generic then ["DeriveGeneric"] else [])
      ++ (case shape of
        MetadataNoFieldSelectors -> ["NoFieldSelectors"]
        MetadataExistential -> ["GADTs"]
        MetadataPatternSynonym -> ["PatternSynonyms"]
        _ -> [])
    pragma extension = "{-# LANGUAGE " ++ extension ++ " #-}"

metadataTemplate :: Bool -> String -> String
metadataTemplate generic template
  | not generic = template
  | otherwise = unlines (concatMap addGenericsImport (lines template))
  where
    addGenericsImport "{{CELL_IMPORTS}}" =
      ["import qualified GHC.Generics as G", "{{CELL_IMPORTS}}"]
    addGenericsImport line = [line]

metadataFieldOwners :: Int -> MetadataShape -> [String] -> [(String, String)]
metadataFieldOwners index shape selectors = case shape of
  MetadataPatternSynonym -> [("MetadataPattern" ++ show index, selector) | selector <- selectors]
  _ ->
    [("MetadataType" ++ show index, selector)
    | selector <- take (if shape == MetadataMultipleConstructors then 2 else 1) selectors]
    ++ if index == 11
      then [("DuplicateMetadataLeft", "duplicateMetadataField")
           ,("DuplicateMetadataRight", "duplicateMetadataField")]
      else []

renderModuleIdentity :: Module -> String
renderModuleIdentity owner = unitString (moduleUnit owner) ++ ":" ++ moduleNameString (moduleName owner)

-- SymbolIdentity serializes module, namespace and occurrence, not GHC Uniques.
-- A same-HscEnv cache lookup must still preserve the exact Name.
publishedNameIdentity :: Name -> (Maybe Module, OccName)
publishedNameIdentity name = (nameModule_maybe name, nameOccName name)

renderPublishedNameIdentity :: Name -> String
renderPublishedNameIdentity name =
  maybe "<no-module>" renderModuleIdentity (nameModule_maybe name)
    ++ "." ++ showSDocUnsafe (ppr (nameOccName name))

renderNameList :: [Name] -> String
renderNameList = intercalate "\n    " . map renderNameWithUnique

renderNameWithUnique :: Name -> String
renderNameWithUnique name = renderPublishedNameIdentity name
  ++ " unique=" ++ show (getKey (nameUnique name))

assertTypedSegmentItemRootsRegistered :: HscEnv -> TypedSegment.PendingTypedSegment -> IO ()
assertTypedSegmentItemRootsRegistered environment pending = do
  let roots = mapMaybe TypedSegment.typedItemRoot (TypedSegment.pendingSegmentItems pending)
  names <- readMVar (nsNames (hsc_NC environment))
  forM_ roots $ \root -> do
    let name = varName root
    case nameModule_maybe name of
      Nothing -> fail ("typed segment item root has no module-owned Name: " ++ renderNameWithUnique name)
      Just owner -> case lookupOrigNameCache names owner (nameOccName name) of
        Just cached | cached == name -> pure ()
        found -> fail ("typed segment item root Name is not the exact cached module/OccName Name: "
          ++ renderNameWithUnique name ++ "; cached="
          ++ maybe "<missing>" renderNameWithUnique found)
  forM_ roots $ \root -> do
    let name = varName root
    owner <- maybe (fail ("typed segment item root has no module-owned Name: "
      ++ renderNameWithUnique name)) pure (nameModule_maybe name)
    repeated <- allocateGlobalBinder (hsc_NC environment) owner (nameOccName name) noSrcSpan
    unless (repeated == name) $ fail
      ("repeated typed segment item root allocation changed its exact Name: "
        ++ renderNameWithUnique name ++ "; returned=" ++ renderNameWithUnique repeated)

data PreparationExpected = PrepareAccepted | PrepareTypedRefusal | PrepareSourceRefusal | PrepareCheckerRefusal

-- The parser retains pragmas/imports as a prologue-only declaration receipt.
-- Use its executable segment, as the production caller does, retaining that
-- prologue for rendering and inference. Authored declaration barriers would
-- need their own genuine compilation and are not part of these fixtures.
fixtureExecutableSegment :: String -> CellSourcePlan -> IO CellSourcePlan
fixtureExecutableSegment name whole = do
  unless (not (any (\item -> sbKind (cellAnalysisVerdict item) == KDecl
      && not (cellAnalysisPrologueOnly item)) (cellPlanItems whole)))
    (fail (name ++ ": semantic fixture contains an authored declaration barrier"))
  case [segment | segment <- cellInferenceSegments whole
      , any ((/= KDecl) . sbKind . cellAnalysisVerdict) (cellPlanItems segment)] of
    [segment] | cellPlanPrologue segment == cellPlanPrologue whole -> pure segment
    _ -> fail (name ++ ": semantic fixture needs one executable segment with its original prologue")

preparationCases :: [(String, PreparationExpected)]
preparationCases =
  [(name, PrepareAccepted) | name <-
    [ "world-bind", "world-default", "let-poly", "num-mr", "num-nomr", "num-scalar-nomr"
    , "numeric-action-mr", "numeric-action-nomr", "read-later", "dependent-later"
    , "nondefaultable-let", "rank-n-value", "explicit-poly", "phantom-let"
    , "scoped-equality", "nested-existential", "patterns", "strict-patterns"
    , "lazy-nested-bottom", "applied-original", "substitution-shadow", "bare-bottom"
    , "constrained-open-let", "zero-let-lazy", "zero-let-bang", "zero-let-strict"
    , "strict-closure-let", "wildcard-action", "bang-wildcard-action"
    , "refutable-failure", "authored-helper-alias", "template-helper-use"
    , "live-checker", "observed-checker" ]]
  ++ [(name, PrepareTypedRefusal) | name <-
    [ "unresolved-action", "unresolved-dependent"
    , "unresolved-phantom-action", "open-let", "cross-item-existential" ]]
  ++ [(name, PrepareSourceRefusal) | name <- ["wrong-row", "wrong-observation-row", "unresolved-read", "world-io", "world-wrong", "world-overlap"]]
  ++ [("world-shadow",PrepareCheckerRefusal)]

preparationTemplate :: String -> String
preparationTemplate owner = preparationTemplateWithHelpers owner ""

preparationTemplateWithHelpers :: String -> String -> String
preparationTemplateWithHelpers = preparationTemplateWithChecker False

preparationTemplateWithChecker :: Bool -> String -> String -> String
preparationTemplateWithChecker world owner helpers = unlines $
  [ "{-# LANGUAGE GHC2024, NamedDefaults, ScopedTypeVariables, TypeApplications, BangPatterns, UndecidableInstances, ExtendedDefaultRules #-}"
  , "{{CELL_PRAGMAS}}"
  , "module " ++ owner ++ " where"
  , "import Control.Monad.Freer (Eff)"
  , "import Data.Proxy"
  , "import Data.Typeable"
  , "import Data.Text (Text)"
  , "import qualified GHC.TypeError as TidepoolWorkbenchTypeError"
  , "import TypedSegmentSupport"
  , "import Tidepool.Effects.Core ()"
  , "{{CELL_IMPORTS}}"
  , preambleDefaultDeclaration
  , "default Applicative (Eff '[])"
  , "default Monad (Eff '[])"
  ] ++ (if world then [] else
  [ "class TidepoolCellPure value"
  , "instance {-# OVERLAPPABLE #-} TidepoolCellPure value"
  , "instance {-# OVERLAPPING #-} TidepoolWorkbenchTypeError.Unsatisfiable ('TidepoolWorkbenchTypeError.Text \"an Eff action must use the current workbench effect row\") => TidepoolCellPure (Eff effects value)"
  , "class TidepoolCellExpression value where { __tidepoolCellExpression :: value -> Eff '[] () }"
  , "instance {-# OVERLAPPING #-} (effects ~ '[]) => TidepoolCellExpression (Eff effects value) where { __tidepoolCellExpression action = action >> pure () }"
  , "instance {-# OVERLAPPABLE #-} TidepoolCellPure value => TidepoolCellExpression value where { __tidepoolCellExpression _ = pure () }"
  ]) ++
  [ "{{CELL_DECLS}}"
  , helpers
  , "__tidepool_cell_check :: Eff '[] ()"
  , "__tidepool_cell_check = do {"
  , "{{CELL_BODY}}"
  , "; pure () }"
  ]

-- This executes the production parsed-source transformation, separately
-- from item extraction and runtime publication. Both programs run with an
-- independent IO trace interpreter; fixed expected outcomes distinguish a
-- shared error in the original and rewritten execution from equivalence.
typedSegmentRewriteSemantics :: IO ()
typedSegmentRewriteSemantics = bracket temporary removeDirectoryRecursive $ \root -> do
  effects <- requiredInput "TIDEPOOL_TEST_EFFECTS_DIR"
  prelude <- requiredInput "TIDEPOOL_PRELUDE_DIR"
  libdir <- getLibdir
  let fixtures = "test-cell-splitter/fixtures/typed-segment-native"
      includes = [root, fixtures, "test-cell-splitter/fixtures/typed-segment-oracle", effects, prelude]
  runGhc (Just libdir) $ do
    flags <- getSessionDynFlags
    void (setSessionDynFlags flags
      { backend = interpreterBackend, ghcLink = LinkInMemory, importPaths = includes
      , packageDBFlags = [PackageDB GlobalPkgDb, ClearPackageDBs] })
    sources <- liftIO $ forM (zip [0 :: Int ..] differentialCases) $ \(index, control) -> do
      body <- readFile (fixtures </> differentialFixture control ++ ".hs")
      let ordinary = "TypedOrdinary" ++ show index
          rewritten = "TypedRewritten" ++ show index
          (pragmas, statements) = span (isPrefixOf "{-# LANGUAGE") (lines body)
          source = unlines pragmas ++ differentialBefore control
            ++ unlines statements ++ differentialAfter control
          template = oracleTemplate ordinary
      wholePlan <- analyzeOrderedCellWithFlags flags template source >>= either (fail . show) pure
      parsed <- fixtureExecutableSegment (differentialFixture control) wholePlan
      let slots = [(ordinal, TypedSegment.ValuePlacement (fromIntegral (ordinal + 1)))
            | ordinal <- [0 .. length (cellPlanItems parsed) - 1]]
      prepared <- either fail pure
        (prepareTypedSegmentSource (BodyTemplate template) parsed (replicate 64 'b') slots)
      let original = preparedTypedSegmentSource prepared
          sourcePath = root </> ordinary ++ ".hs"
      writeFile sourcePath (original ++ oracleEntry (preparedTypedSegmentPlan prepared))
      pure (control, ordinary, rewritten, sourcePath, prepared)
    originalTargets <- mapM (\(_, _, _, path, _) -> guessTarget path Nothing Nothing) sources
    setTargets originalTargets
    void (depanal [] False)
    rewrittenPaths <- forM sources $ \(_, ordinary, rewritten, _, prepared) -> do
      summary <- getModSummary (mkModuleName ordinary)
      parsed <- parseModule summary
      transformed <- liftIO (rewriteParsedSegmentRoot (preparedTypedSegmentOperations prepared)
        (preparedTypedSegmentPlan prepared) (ms_hspp_opts summary) (pm_parsed_source parsed))
      -- Preserve the actual source pragmas: ParsedModule's printed AST does
      -- not include the header's LANGUAGE directives. Only the module owner
      -- changes so both programs can be loaded in the same interpreter.
      let pragmas = unlines (takeWhile (not . isPrefixOf "module ")
            (lines (preparedTypedSegmentSource prepared)))
          rendered = unlines [if ("module " ++ ordinary ++ " ") `isPrefixOf` line
            then "module " ++ rewritten ++ " where" else line
            | line <- lines (showSDocUnsafe (ppr transformed))]
          path = root </> rewritten ++ ".hs"
      liftIO (writeFile path (pragmas ++ rendered))
      pure path
    rewrittenTargets <- mapM (\path -> guessTarget path Nothing Nothing) rewrittenPaths
    setTargets (originalTargets ++ rewrittenTargets)
    loaded <- load LoadAllTargets
    case loaded of Failed -> liftIO (fail "differential oracle programs failed to load"); Succeeded -> pure ()
    forM_ sources $ \(control, ordinary, rewritten, _, _) -> do
      original <- execute ordinary
      transformed <- execute rewritten
      liftIO $ do
        let expected = (differentialTrace control, differentialFailure control)
            outcome (values, exception) = (values, isJust exception)
        unless (outcome original == expected)
          (fail (differentialFixture control ++ ": ordinary GHC result " ++ show original ++ " /= " ++ show expected))
        unless (outcome transformed == expected)
          (fail (differentialFixture control ++ ": production rewrite result " ++ show transformed ++ " /= " ++ show expected))
        unless (original == transformed)
          (fail (differentialFixture control ++ ": production rewrite changed the complete language exception message/category"))
    liftIO (putStrLn ("production rewrite differential: " ++ show (length sources)
      ++ " histories, " ++ show (2 * length sources) ++ " executed programs"))
  where
    execute owner = do
      setContext [IIDecl (simpleImportDecl (mkModuleName owner))
        , IIDecl (simpleImportDecl (mkModuleName "Prelude"))]
      value <- compileExpr "(oracleRun :: IO ([Int], Maybe (Either String String)))"
      result <- liftIO (unsafeCoerce value :: IO ([Int], Maybe (Either String String)))
      -- Finish the shared base-type result before changing interpreter scope.
      void (liftIO (evaluate (length (show result))))
      pure result

data DifferentialCase = DifferentialCase
  { differentialFixture :: String
  , differentialBefore :: String
  , differentialAfter :: String
  , differentialTrace :: [Int]
  , differentialFailure :: Bool
  }

differentialCases :: [DifferentialCase]
differentialCases =
  [ success "let-poly" "_ <- record intValue\n_ <- record (if boolValue then 1 else 0)\n_ <- record constantValue\n" [3, 1, 7]
  , success "num-mr" "_ <- record intValue\n_ <- record doubleValue\n" [3, 4]
  , success "num-nomr" "_ <- record intValue\n_ <- record doubleValue\n" [3, 4]
  , success "num-scalar-nomr" "_ <- record intValue\n_ <- record doubleValue\n" [9, 11]
  , success "read-later" "_ <- record answer\n" [8]
  , success "dependent-later" "_ <- record answer\n" [9]
  , success "patterns" "_ <- record answer\n" [134]
  , success "substitution-shadow" "_ <- record first\n_ <- record second\n" [4, 13]
  , success "lazy-nested-bottom" "_ <- record answer\n" [7]
  , success "nested-existential" "_ <- record (if name == \"Int\" then 41 else 0)\n" [41]
  , success "cross-item-existential" "_ <- record (if name == \"Int\" then 41 else 0)\n" [41]
  , success "rank-n-value" "_ <- record intValue\n_ <- record doubleValue\n" [9, 11]
  , success "nondefaultable-let" "_ <- record intValue\n_ <- record doubleValue\n" [17, 20]
  , success "scoped-equality" "_ <- record answer\n" [12]
  , success "zero-let-lazy" "_ <- record 2\n" [1, 2]
  , failure "zero-let-bang"
  , failure "zero-let-strict"
  , failure "strict-closure-let"
  , success "wildcard-action" "_ <- record 2\n" [1, 2]
  , failure "bang-wildcard-action"
  , failure "refutable-failure"
  , DifferentialCase "applied-original" "_ <- record 1\n" "_ <- record answer\n" [1] True
  , success "authored-helper-alias" "_ <- record answer\n" [9]
  ]
  where
    success name after values = DifferentialCase name (before name) after values False
    failure name = DifferentialCase name "_ <- record 1\n" "_ <- record 2\n" [1] True
    before name | name `elem` ["zero-let-lazy", "wildcard-action"] = "_ <- record 1\n"
                | otherwise = ""

oracleTemplate :: String -> String
oracleTemplate owner = unlines
  [ "{-# LANGUAGE GHC2024, NamedDefaults, ScopedTypeVariables, TypeApplications, BangPatterns, ExtendedDefaultRules #-}"
  , "{{CELL_PRAGMAS}}"
  , "module " ++ owner ++ " where"
  , "import Control.Monad.Freer (Eff)"
  , "import Data.Proxy"
  , "import Data.Typeable"
  , "import Data.Text (Text)"
  , "import TypedSegmentSupport"
  , "import TypedSegmentOracleSupport"
  , "import Tidepool.Effects.Core ()"
  , "{{CELL_IMPORTS}}"
  , preambleDefaultDeclaration
  , "default Applicative (Eff '[IO])"
  , "default Monad (Eff '[IO])"
  , "{{CELL_DECLS}}"
  , "__tidepool_cell_check :: Eff '[IO] ()"
  , "__tidepool_cell_check = do {"
  , "{{CELL_BODY}}"
  , "; pure () }"
  ]

oracleEntry :: TypedSegment.TypedSegmentPlan -> String
oracleEntry plan = "\noracleRun :: IO ([Int], Maybe (Either String String))\noracleRun = check "
  ++ TypedSegment.typedSegmentPlanRoot plan ++ "\n"

temporary :: IO FilePath
temporary = do
  tmp <- getTemporaryDirectory
  (path, handle) <- openTempFile tmp "typed-segment-differential"
  hClose handle
  removeFile path
  createDirectory path
  pure path
