module Main (main, tests) where

import Tidepool.GhcPipeline (pprNativeInputBasis)
import Tidepool.PreparedStg.Internal (PreparedModule(..))
import Tidepool.Test.Runner (TestTree, runTests, testCase, testGroup)

import Control.Exception (SomeException, bracket, evaluate, fromException, throwIO, try)
import Control.Monad (unless, forM, forM_)
import Control.Monad.IO.Class (liftIO)
import Data.ByteString qualified as BS
import Data.Either (isLeft)
import Data.Foldable (toList)
import Data.IntMap.Strict qualified as IntMap
import Data.IORef (modifyIORef', newIORef, readIORef)
import Data.List (find, isInfixOf, nub, sort, sortOn, foldl')
import Data.List.NonEmpty (NonEmpty(..))
import Data.Maybe (isJust, isNothing)
import Data.String (fromString)
import Data.Set qualified as Set
import Data.Text qualified as Text
import Data.Text.Encoding qualified as TextEncoding
import GHC (runGhc, getSession, setSession, moduleNameString, mkModuleName, ModSummary(ms_location), ms_mod_name)
import GHC.Driver.Env (HscEnv(..), hsc_HPT, hsc_mod_graph, hscUpdateHPT)
import GHC.Utils.TmpFs (TmpFs, initTmpFs)
import GHC.Unit.Finder (initFinderCache)
import GHC.Unit.Module.Graph (ModuleGraphNode(..), mgModSummaries')
import GHC.Unit.Module.ModGuts (CgGuts(..))
import GHC.Unit.Home.ModInfo (HomeModInfo(..), addToHpt, lookupHpt, delFromHpt)
import GHC.Unit.Env (UnitEnv(..))
import GHC.Unit.External (ExternalUnitCache(..), ExternalPackageState(..))
import GHC.Unit.Module.ModDetails (ModDetails(..))
import GHC.Unit.Module.Env (extendModuleEnv)
import GHC.Types.TypeEnv (emptyTypeEnv, plusTypeEnv)
import GHC.Builtin.Types (boolTy)
import GHC.Core (Bind(Rec), Expr(..), bindersOf, bindersOfBinds, flattenBinds)
import GHC.Core.Class (className)
import GHC.Core.DataCon (dataConName, dataConRepArgTys)
import GHC.Core.DataCon qualified as DC
import GHC.Core.TyCon (PromDataConInfo(NoPromInfo))
import GHC.Core.TyCon qualified as TC
import GHC.Core.Type (mkTyConApp, splitTyConApp_maybe, typeKind)
import GHC.Core.Coercion (mkNomReflCo)
import GHC.Builtin.Types (intTyCon)
import GHC.Builtin.Types.Prim (wordPrimTy)
import GHC.Core.FVs (exprSomeFreeVarsList)
import GHC.Core.TyCo.Rep (Scaled(..), Type(TyConApp, CastTy))
import GHC.Tc.Utils.TcType (tcSplitDFunTy)
import GHC.Types.Id (idName, idType, isDFunId, mkVanillaGlobal)
import GHC.Types.Var (varName, varUnique)
import GHC.Types.Unique.Set (elementOfUniqSet)
import GHC.Types.Name (isSystemName, mkExternalName, mkSystemName, nameModule_maybe, nameOccName, setNameUnique)
import GHC.Types.Unique (mkUnique, getKey)
import GHC.Types.Name.Occurrence (mkTcOcc, mkVarOcc, occNameString)
import GHC.Types.SrcLoc (noSrcSpan)
import GHC.Types.Id.Make (nospecId)
import GHC.Types.RepType (typePrimRep_maybe)
import GHC.Core.TyCo.Compare (eqType)
import Tidepool.PreparedSites qualified as Sites
import Tidepool.SiteClassifier
  ( SiteFailure(..), classifySiteOccurrence, isNospecVar, stripNospecSpine )
import GHC.Unit.Module (mkModule)
import GHC.Unit.Types (moduleName, stringToUnit)
import System.Directory
  ( copyFile, createDirectory, createDirectoryIfMissing, getTemporaryDirectory, makeAbsolute, removeFile, removePathForcibly )
import System.IO (openTempFile, hClose)
import System.Environment (getEnv)
import System.Mem.StableName (StableName, makeStableName)
import System.Mem (performMajorGC)
import System.Mem.Weak (Weak, deRefWeak, mkWeakPtr)
import System.FilePath ((</>))
import GHC.Types.SourceError (SourceError)
import Tidepool.DiagJson (Diag(..), DiagSeverity(..), diagsFromSourceError)
import Tidepool.GhcPipeline
  ( PipelineSelection(..), PreparedPipelineResult, pprPipelineResult, pprModules, pprFinalizedModules
  , CompilePurpose(..), prHscEnv, prShippedSources, prCanonicalInterfaceAdmissions, runPipelineSelected
  , withResidentPipelineSelected )
import Tidepool.PreparedStg
  ( PreparedCoverage(..), preparedBindingGroups, pmModule, pmCoverage, pmBindings, pmYieldSites, pmPreparedSites, pmTypeGraph, pmSiteRejections
  , RecoveredModuleInput(..), prepareRecoveredModule, prepareRecoveredBodies, newPreparedBodyCache, newPreparedBodyPreparer
  , preparedUsesSiteAuthority, filterPreparedBindings, preparedRejectsIntrinsic
  , resolvePreparedSiteEnvironment, preparedSiteDependenciesMatch, preparedSiteDependenciesEquivalent )
import Tidepool.PreparedStg qualified as Prepared
import Tidepool.ArtifactBytes (artifactBytes)
import Tidepool.FinalizedCore (captureFinalizedCore, decodeFinalizedCore, attachFinalizedCore)
import Tidepool.Identity (nameSymbolIdentity)
import Tidepool.ConstructorIdentity (issuedDataCon)
import Tidepool.FinalizedModule (FinalizedModule, finalizedHomeModInfo, finalizedTidyGuts)
import Tidepool.ExactHydration
  ( forkExactContext, ExactIfaceArtifact(..), exactInterfaceOperations, runExactInterfaceOperation
  , hydrateExactScope )
import Tidepool.WorldSources (worldSources)
import Tidepool.ExactScope (ShippedSources(..), readExactScope, scopeCanonicalInterfaces, CanonicalInterfaceAdmission(..), canonicalInterfaceInput, canonicalProofInterfaceBody, scopeInterfaces, readScopedInterfaces)
import Tidepool.HomeProducts.Internal (withCompilerInterfaceViews, materializeCapturedInterfaceView, registerBackedInterface)
import Tidepool.Test.GenuineCandidate (FixtureCompilerInput(..), captureCompilerFixture, writeGenuineMetadataScope)
import Tidepool.FatIface.Internal (issueOwnerInterfaceContext)
import GHC.Unit.Module.ModIface (mi_module)
import Tidepool.FatIface qualified as Outline
import Tidepool.FatIface
  ( OwnerInterfaceContext, ownerInterfaceLocation, ownerInterfaceTyCons, ownerInterfaceEntries, newOwnerInterfaceCache, cacheOwnerInterface )
import qualified Data.Map.Strict as Map
import qualified Tidepool.ExecutionProjection as Projection
import qualified Tidepool.ExecutionSchema as Schema
import qualified Tidepool.TypePolicy as TypePolicy
import Tidepool.EffectSchema
  ( SiteDelivery(..), SiteType(..), SiteWireSource(..), YieldSite(..)
  , sitedVerbs, verbKey, vsDelivery, vsModule, vsName, vsSitedModule, vsSitedName, vsWireSource )
import Tidepool.ExecutionEncode (encodeWireProgram, encodeProjectedGroup)
import Tidepool.ExecutionIR
  ( LiteralInventory(..), PreparedFact(..), PreparedInventory(..), PreparedSupport(..), inventoryPreparedModule
  , renderPreparedInventory )
import Tidepool.PreparedSites
  ( PreparedSite(..), SiteRejection(..), lookupPreparedVerb, resolvePreparedSiblings )
import RetainedPluginTest (verifyCompilerReuse, verifyPreparedScope, verifyNativeBoundary)
import ModuleProductRoundtripTest
  ( verifyModuleProductInterfaceRoundtrip, verifyOriginalProductCatalogue )
import TypeEvidenceChecks
  ( runTypeEvidenceChecks, runTypeIdentityParityChecks, runNestedTypeSiteIdentityCheck )
import SiteComponentHistoryChecks (verifySiteComponentHistories)
import Tidepool.PreparedJson (JsonAuthority, resolveJsonAuthority, JsonSourceOriginFailure(..), captureCompletedJsonSourceOrigins, resolveJsonAuthorityWithCompletedSources, resolveJsonAuthorityWithCanonicalInterfaces)
import Tidepool.HostBindingAuthority
  ( HostBindingAuthority(..), resolveHostBindingAuthorities
  , hostBindingRepresentationForType, hostBindingRepresentationAuthority
  , hostBindingRepresentationConstructors
  , HostBindingDecision(..), classifyHostBinding )

assert :: Bool -> String -> IO ()
assert ok message = unless ok (ioError (userError message))

preparedShape :: PreparedPipelineResult -> [(String, Int)]
preparedShape = sort . map shape . pprModules
  where
    shape prepared =
      ( moduleNameString (moduleName (pmModule prepared))
      , length (pmBindings prepared)
      )

allPreparedEvidence :: PreparedPipelineResult -> [String]
allPreparedEvidence = sort . map (renderPreparedInventory . inventoryPreparedModule) . pprModules

assertProductionFacts :: PreparedPipelineResult -> IO ()
assertProductionFacts result = do
  let facts = concatMap (foldr (:) [] . inventoryFacts . inventoryPreparedModule) (pprModules result)
      literals = concatMap (foldr (:) [] . inventoryLiterals . inventoryPreparedModule) (pprModules result)
  assert (any isImport facts) "prepared inventory omitted imported identities"
  assert (any isOperation facts) "prepared inventory omitted operation signatures"
  assert (any isTagCount facts) "prepared inventory omitted tag-inference evidence"
  assert (any isConstructor facts) "prepared inventory omitted constructor layouts"
  assert (any isNulPolicy facts) "prepared inventory omitted the explicit embedded-NUL support decision"
  assert (any isNulLiteral literals) "prepared inventory did not retain the embedded-NUL bytes"
 where
  isImport ImportedValue{} = True; isImport _ = False
  isOperation OperationSignature{} = True; isOperation _ = False
  isTagCount TagInferenceCount{} = True; isTagCount _ = False
  isConstructor ConstructorLayout{} = True; isConstructor _ = False
  isNulPolicy (SupportStatus EmbeddedNulStringsRetainedAsModifiedUtf8) = True; isNulPolicy _ = False
  isNulLiteral (StringLiteral bytes _) = 0 `elem` bytes || [0xC0, 0x80] `isInfixOf` bytes
  isNulLiteral _ = False

preparedEvidence :: String -> PreparedPipelineResult -> (String, [YieldSite])
preparedEvidence wanted result = case filter isWanted (pprModules result) of
  [prepared] ->
    (renderPreparedInventory (inventoryPreparedModule prepared), pmYieldSites prepared)
  modules -> error ("expected one prepared module " ++ wanted ++ ", got "
    ++ show (map (moduleNameString . moduleName . pmModule) modules))
  where
    isWanted = (== wanted) . moduleNameString . moduleName . pmModule

-- | Project one entry of a prepared fixture module, as the extractor does.
projectEntry :: PreparedPipelineResult -> String -> String
  -> Map.Map Schema.SymbolIdentity Word -> Either Projection.ProjectionError Schema.WireProgram
projectEntry result modul entry retained =
  projectEntryWithAux result modul entry [] retained

projectEntryWithJsonAuthority :: Projection.ProjectionContext -> PreparedPipelineResult
  -> String -> Either Projection.ProjectionError Schema.WireProgram
projectEntryWithJsonAuthority context result entry =
  Projection.projectPreparedTarget
    (context { Projection.projectionEntry = (Projection.projectionEntry context)
      { Schema.symbolOccurrence = fromString entry } }) (pprModules result)

jsonProjectionContext :: JsonAuthority -> PreparedPipelineResult -> String -> String
  -> IO Projection.ProjectionContext
jsonProjectionContext authority result modul entry = do
  textAuthority <- Projection.resolveTextPackageUnit (prHscEnv (pprPipelineResult result))
    >>= maybe (ioError (userError "JSON projection lacks its selected compiler Text package")) pure
  pure Projection.ProjectionContext
    { Projection.projectionProfile = "ghc-9.12-prepared-stg"
    , Projection.projectionToolchain = "ghc-9.12.2"
    , Projection.projectionTarget =
        Schema.TargetDescriptor Schema.X86_64 Schema.LittleEndian 64 64 "sysv64" []
    , Projection.projectionRetainedGenerations = mempty
    , Projection.projectionCurrentOriginals = mempty
    , Projection.projectionEntry = Schema.SymbolIdentity "main" (fromString modul)
        "value" (fromString entry) Nothing
    , Projection.projectionAuxiliaryRoots = []
    , Projection.projectionFormattingAuthority = Nothing
    , Projection.projectionTimeAuthority = Nothing
    , Projection.projectionJsonAuthority = Just authority
    , Projection.projectionTextUnit = Just textAuthority
    }

-- | 'projectEntry' plus a set of auxiliary root occurrences in the same
-- module (mirroring the fixed entries beside a turn's resume entry): admitted
-- the same way as a turn's own auxiliary roots, so a
-- fixture can assert that an auxiliary root's own result type is interned
-- even when the selected entry never otherwise reaches it.
projectEntryWithAux :: PreparedPipelineResult -> String -> String -> [String]
  -> Map.Map Schema.SymbolIdentity Word -> Either Projection.ProjectionError Schema.WireProgram
projectEntryWithAux result = projectModulesWithAux (pprModules result)

projectModulesWithAux :: [PreparedModule] -> String -> String -> [String]
  -> Map.Map Schema.SymbolIdentity Word -> Either Projection.ProjectionError Schema.WireProgram
projectModulesWithAux modules modul entry auxEntries retained =
  Projection.projectPreparedTarget (fixtureProjectionContext modul entry auxEntries retained) modules

fixtureProjectionContext :: String -> String -> [String] -> Map.Map Schema.SymbolIdentity Word
  -> Projection.ProjectionContext
fixtureProjectionContext modul entry auxEntries retained =
  Projection.ProjectionContext
    { Projection.projectionProfile = "ghc-9.12-prepared-stg"
    , Projection.projectionToolchain = "ghc-9.12.2"
    , Projection.projectionTarget =
        Schema.TargetDescriptor Schema.X86_64 Schema.LittleEndian 64 64 "sysv64" []
    , Projection.projectionRetainedGenerations = Map.map fromIntegral retained
    , Projection.projectionCurrentOriginals = mempty
    , Projection.projectionEntry = Schema.SymbolIdentity "main" (fromString modul) "value" (fromString entry) Nothing
    , Projection.projectionAuxiliaryRoots =
        [ Schema.SymbolIdentity "main" (fromString modul) "value" (fromString aux) Nothing
        | aux <- auxEntries ]
    , Projection.projectionFormattingAuthority = Nothing
    , Projection.projectionTimeAuthority = Nothing
    , projectionJsonAuthority = Nothing
    , Projection.projectionTextUnit = Nothing
    }

-- | A deferred typed-site failure is raised exactly when projection reaches it.
assertSiteRejection :: String -> String -> Either Projection.ProjectionError Schema.WireProgram -> IO ()
assertSiteRejection label needle outcome = case outcome of
  Left (Projection.RejectedTypedSite message)
    | needle `isInfixOf` show message -> pure ()
  other -> ioError (userError (label ++ ": expected a typed-site rejection containing "
    ++ show needle ++ ", got " ++ either show (const "a projected program") other))

assertProjects :: String -> Either Projection.ProjectionError Schema.WireProgram -> IO ()
assertProjects label outcome = case outcome of
  Right _ -> pure ()
  Left failure -> ioError (userError (label ++ ": projection failed: " ++ show failure))

verifyJsonDependencyAuthority :: FilePath -> IO ()
verifyJsonDependencyAuthority dir = do
  effects <- getEnv "TIDEPOOL_TEST_EFFECTS_DIR"
  let fixture = "test-prepared-stg/JsonAuthorityContract.hs"
      shadowRoot = dir </> "json-shadow"
      shadowDirectory = shadowRoot </> "Tidepool" </> "Aeson"
  trusted <- runPipelineSelected PreparedStg fixture ["test-prepared-stg", "lib", effects]
  trustedAuthority <- resolveJsonAuthority (prShippedSources (pprPipelineResult trusted)) (prHscEnv (pprPipelineResult trusted))
  assert (trustedAuthority /= Nothing) "shipped JSON dependency graph lacks authority"
  trustedOwner <- maybe (ioError (userError "installed JSON owners did not resolve")) pure
    trustedAuthority
  verifyJsonLayoutDemand trustedOwner trusted
  verifyNominalJsonConstructorDemand dir
  source <- readUtf8Source "lib/Tidepool/Aeson/Scientific.hs"
  let shadow = Text.replace "coefficient (Scientific c _) = c"
        "coefficient (Scientific c _) = c + 1" source
  assert (shadow /= source) "Scientific shadow fixture did not change semantics"
  createDirectoryIfMissing True shadowDirectory
  writeUtf8Source (shadowDirectory </> "Scientific.hs") shadow
  substituted <- runPipelineSelected PreparedStg fixture
    [shadowRoot, "test-prepared-stg", "lib", effects]
  substitutedAuthority <- resolveJsonAuthority (prShippedSources (pprPipelineResult substituted)) (prHscEnv (pprPipelineResult substituted))
  assert (substitutedAuthority == Nothing)
    "JSON authority admitted a same-shaped Scientific dependency with changed semantics"
  let eitherRoot = dir </> "json-either-shadow"
      eitherDirectory = eitherRoot </> "GHC" </> "Internal" </> "Data"
  createDirectoryIfMissing True eitherDirectory
  writeFile (eitherDirectory </> "Either.hs") (unlines
    [ "{-# LANGUAGE NoImplicitPrelude #-}"
    , "module GHC.Internal.Data.Either (Either(..)) where"
    , "data Either a b = Left a | Right a"
    ])
  writeFile (eitherRoot </> "Prelude.hs") (unlines
    [ "{-# LANGUAGE PackageImports #-}"
    , "module Prelude (module Base, Either(..)) where"
    , "import \"base\" Prelude as Base hiding (Either(..))"
    , "import GHC.Internal.Data.Either (Either(..))"
    ])
  let eitherFixture = eitherRoot </> "JsonEitherAuthorityContract.hs"
  writeFile eitherFixture (unlines
    [ "module JsonEitherAuthorityContract where"
    , "import Data.Text (Text)"
    , "import Tidepool.Aeson.Value (Value, eitherDecodeValue)"
    , "result :: Text -> Either Text Value"
    , "result = eitherDecodeValue"
    ])
  shadowedEither <- runPipelineSelected PreparedStg eitherFixture
    [eitherRoot, "test-prepared-stg", "lib"]
  shadowedEitherAuthority <- resolveJsonAuthority (prShippedSources (pprPipelineResult shadowedEither))
    (prHscEnv (pprPipelineResult shadowedEither))
  authority <- maybe (ioError (userError "installed JSON owners did not resolve")) pure
    shadowedEitherAuthority
  eitherContext <- jsonProjectionContext authority shadowedEither
    "JsonEitherAuthorityContract" "result"
  case projectEntryWithJsonAuthority eitherContext shadowedEither "result" of
    Left (Projection.UnsupportedPreparedShape detail)
      | "InvalidJsonType" `Text.isInfixOf` detail -> pure ()
    outcome -> ioError (userError
      ("JSON authority admitted a home-shadowed Either dependency: "
        ++ either show (const "projected") outcome))

-- Real compiler captures and the existing Rust metadata issuer supply both
-- versions. Crossed HPT rows below are deliberate substitutions of genuine
-- products, not claims that GHC issued those mixed environments.
verifyCompletedJsonOrigins :: FilePath -> IO ()
verifyCompletedJsonOrigins dir = do
  effects <- getEnv "TIDEPOOL_TEST_EFFECTS_DIR"
  libdir <- getEnv "TIDEPOOL_GHC_LIBDIR"
  let fixture = "test-prepared-stg/JsonAuthorityContract.hs"
      includes = ["test-prepared-stg","lib",effects]
      names = ["Tidepool.Aeson.Value","Tidepool.Aeson.Scientific"]
      capture label prepared selectedIncludes = do
        let directory = dir </> label
        createDirectory directory
        source <- makeAbsolute fixture
        roots <- mapM makeAbsolute selectedIncludes
        capture <- captureCompilerFixture (FixtureCompilerInput directory source roots) prepared
        path <- writeGenuineMetadataScope directory names capture
        scope <- readExactScope path >>= either fail pure
        let proofs = Map.mapMaybe (\case ModuleInterfaceAdmission proof -> Just proof; _ -> Nothing)
              (scopeCanonicalInterfaces scope)
        forM_ names $ \name -> assert (Map.member ("main",name) proofs)
          ("completed JSON fixture omitted its actual source admission: " ++ name)
        pure (scope,proofs)
      requireFailure label expected operation = do
        outcome <- try operation
        case outcome of
          Left failure | expected failure -> pure ()
          Left failure -> fail (label ++ ": another JSON source refusal: " ++ show failure)
          Right _ -> fail (label ++ ": admitted a substituted JSON source owner")
  withResidentPipelineSelected [] $ \compile -> do
    trusted <- compile (PreparedProducts Nothing) Set.empty GeneralCompile Nothing fixture includes Nothing
    let environment = prHscEnv (pprPipelineResult trusted)
    (scope,proofs) <- capture "trusted-origins" trusted includes
    -- Host-built values arrive with TYPE custody but no lexical imports.
    -- Run the exact reader and hydration path with an empty source search.
    exact <- forkExactContext environment
    let operations = exactInterfaceOperations (\action -> runGhc (Just libdir) (setSession exact >> action)) []
    runExactInterfaceOperation operations $ \initial -> do
      loaded <- readScopedInterfaces initial scope [artifact | (artifact,_,_) <- scopeInterfaces scope]
        >>= either fail pure
      hydrated <- hydrateExactScope initial loaded
      let selected = scopeCanonicalInterfaces scope
          resolve = resolveJsonAuthorityWithCanonicalInterfaces (HydratedTypeSources loaded)
          scientificOwner = ("main","Tidepool.Aeson.Scientific")
      unavailable <- resolveJsonAuthorityWithCanonicalInterfaces PhysicalSources hydrated selected
      assert (unavailable == Nothing) "TYPE-only JSON operation unexpectedly exposed a lexical source"
      authenticated <- resolve hydrated selected
      assert (authenticated /= Nothing) "exact JSON authority depended on lexical source visibility"
      missing <- resolve hydrated (Map.delete scientificOwner selected)
      assert (missing == Nothing) "TYPE-only JSON authority accepted an incomplete proof"
      substituted <- resolve environment selected
      assert (substituted == Nothing) "TYPE-only JSON authority borrowed an unselected interface allocation"
    origins <- captureCompletedJsonSourceOrigins environment proofs >>= maybe
      (fail "completed source issuer omitted the JSON pair") pure
    incomplete <- captureCompletedJsonSourceOrigins environment (Map.delete ("main","Tidepool.Aeson.Scientific") proofs)
    assert (case incomplete of Nothing -> True; _ -> False) "partial JSON source pair granted authority"
    closed <- either fail (pure . CapturedSources) (worldSources (BS.replicate 32 0) [])
    diskAuthority <- resolveJsonAuthority PhysicalSources environment
    assert (diskAuthority /= Nothing) "trusted JSON control lacks its current source"
    unavailable <- resolveJsonAuthorityWithCompletedSources closed environment Map.empty (Just origins)
    assert (unavailable == Nothing) "completed JSON proof replaced an unavailable current source"
    forked <- forkExactContext environment
    runGhc (Just libdir) $ do
      setSession forked
      withCompilerInterfaceViews $ \views -> liftIO $ do
        forM_ names $ \name -> do
          proof <- maybe (fail "JSON origin missing") pure (Map.lookup ("main",name) proofs)
          let (artifact,_,_) = canonicalInterfaceInput proof
          body <- canonicalProofInterfaceBody proof artifact
          home <- maybe (fail "JSON origin lost its selected HMI") pure
            (lookupHpt (hsc_HPT forked) (mkModuleName name))
          view <- materializeCapturedInterfaceView views (hm_iface home) body
          registerBackedInterface forked (mi_module (hm_iface home)) (exactSha256 artifact) view
        missing <- resolveJsonAuthority PhysicalSources forked
        assert (missing == Nothing) "virtual JSON control unexpectedly retained a physical source proof"
        carried <- resolveJsonAuthorityWithCompletedSources PhysicalSources forked Map.empty (Just origins)
        assert (carried /= Nothing) "completed JSON origins were lost at the virtual interface view"
        virtual <- resolveJsonAuthorityWithCompletedSources closed forked Map.empty (Just origins)
        assert (virtual == carried) "virtual JSON origins depended on current source availability"
        let absent = hscUpdateHPT (\table -> delFromHpt table (mkModuleName "Tidepool.Aeson.Scientific")) forked
        requireFailure "missing selected Scientific" (== JsonSourceHomeMissing ("main","Tidepool.Aeson.Scientific"))
          (resolveJsonAuthorityWithCompletedSources PhysicalSources absent Map.empty (Just origins))
    source <- readUtf8Source "lib/Tidepool/Aeson/Scientific.hs"
    let shadowRoot = dir </> "version-shadow"
        shadowDirectory = shadowRoot </> "Tidepool" </> "Aeson"
        shadow = Text.replace "  ( Scientific(..)" "  ( Scientific(..), completedJsonVersionControl" source
          <> "\ncompletedJsonVersionControl :: Bool\ncompletedJsonVersionControl = True\n"
    assert (shadow /= source) "Scientific version control did not change source"
    createDirectoryIfMissing True shadowDirectory
    writeUtf8Source (shadowDirectory </> "Scientific.hs") shadow
    changed <- compile (PreparedProducts Nothing) Set.empty GeneralCompile Nothing fixture (shadowRoot:includes) Nothing
    let current = prHscEnv (pprPipelineResult changed)
    scientific <- maybe (fail "changed Scientific lacks its actual completed HMI") pure
      (lookupHpt (hsc_HPT current) (mkModuleName "Tidepool.Aeson.Scientific"))
    let crossed = hscUpdateHPT (\table -> addToHpt table (mkModuleName "Tidepool.Aeson.Scientific") scientific) environment
    requireFailure "changed selected Scientific" (\case
      JsonSourceInterfaceMismatch ("main","Tidepool.Aeson.Scientific") expected actual -> expected /= actual
      _ -> False) (resolveJsonAuthorityWithCompletedSources PhysicalSources crossed Map.empty (Just origins))
    (_,changedProofs) <- capture "changed-origins" changed (shadowRoot:includes)
    requireFailure "competing selected Scientific origin" (== JsonSelectedOriginConflict ("main","Tidepool.Aeson.Scientific"))
      (resolveJsonAuthorityWithCompletedSources PhysicalSources environment
        (Map.map ModuleInterfaceAdmission (Map.restrictKeys changedProofs (Set.singleton ("main","Tidepool.Aeson.Scientific"))))
        (Just origins))
    let mixed = Map.union (Map.restrictKeys changedProofs (Set.singleton ("main","Tidepool.Aeson.Scientific"))) proofs
    requireFailure "crossed Scientific requirement" (\case JsonScientificRequirementMismatch _ _ -> True; _ -> False)
      (captureCompletedJsonSourceOrigins environment mixed)
    changedOrigins <- captureCompletedJsonSourceOrigins current changedProofs >>= maybe (fail "changed source pair absent") pure
    refusedShadow <- resolveJsonAuthorityWithCompletedSources PhysicalSources current Map.empty (Just changedOrigins)
    assert (refusedShadow == Nothing) "carried metadata admitted a non-shipped Scientific source"
    foreignEnvironment <- runGhc (Just libdir) getSession
    requireFailure "foreign compiler issuer" (== JsonSourceIssuerMismatch)
      (resolveJsonAuthorityWithCompletedSources PhysicalSources foreignEnvironment Map.empty (Just origins))

verifyJsonLayoutDemand :: JsonAuthority -> PreparedPipelineResult -> IO ()
verifyJsonLayoutDemand authority result = do
  context <- jsonProjectionContext authority result "JsonAuthorityContract" "unrelated"
  let plain = context { Projection.projectionJsonAuthority = Nothing }
      project = Projection.projectPreparedTarget
      require :: Show failure => String -> Either failure value -> IO value
      require label = either (ioError . userError . ((label ++ ": ") ++) . show) pure
  unrelated <- require "unrelated target" (project context (pprModules result))
  plainUnrelated <- require "unrelated target without authority" (project plain (pprModules result))
  assert (unrelated == plainUnrelated)
    "unused JSON authority changed an unrelated executable's declarations or bytes"
  prepared <- case filter ((== "JsonAuthorityContract") . moduleNameString . moduleName . pmModule)
      (pprModules result) of
    [value] -> pure value
    _ -> ioError (userError "JSON demand fixture lacks its prepared owner")
  -- Reuse the same compiled owner, but project an unrelated Int entry. Its
  -- executable closure cannot accidentally supply the host representation.
  let bindingType occurrence = case
        [idType binder | (binding, _) <- pmBindings prepared
          , binder <- Projection.topBinders binding
          , occNameString (nameOccName (idName binder)) == occurrence] of
        [ty] -> pure ty
        _ -> ioError (userError ("missing unique host representation type: " ++ occurrence))
      pipeline = pprPipelineResult result
  jsonType <- bindingType "hostValue"
  textType <- bindingType "result"
  jobType <- bindingType "hostJob"
  ordinaryType <- bindingType "unrelated"
  authorities <- resolveHostBindingAuthorities (prShippedSources pipeline) [jsonType, textType, jobType] (prHscEnv pipeline)
    (prCanonicalInterfaceAdmissions pipeline)
  jsonRepresentation <- maybe (ioError (userError "Value lacks a complete host representation")) pure
    (hostBindingRepresentationForType authorities jsonType)
  textRepresentation <- maybe (ioError (userError "Text lacks a complete host representation")) pure
    (hostBindingRepresentationForType authorities textType)
  case classifyHostBinding authorities jobType of
    NotHostBinding -> pure ()
    _ -> ioError (userError "ordinary Job acquired a host classification")
  case classifyHostBinding authorities ordinaryType of
    NotHostBinding -> pure ()
    _ -> ioError (userError "ordinary Int acquired a host classification")
  assert (hostBindingRepresentationAuthority jsonRepresentation == JsonValueAuthority
      && hostBindingRepresentationAuthority textRepresentation == TextAuthority)
    "host representation lost its authenticated root authority"
  selected <- require "unrelated prepared selection"
    (Projection.prepareProjection plain (pprModules result))
  (jsonCarrier, jsonConstructors) <- require "bound JSON representation"
    (Projection.projectSelectedWithHostBindings [jsonRepresentation] selected)
  case Schema.programJsonLayout jsonCarrier of
    Just layout -> assert (length (toList layout) == 18 && all
        (\(Schema.ConstructorId index) -> fromIntegral index < length (Schema.programConstructors jsonCarrier))
        (toList layout)) "bound JSON representation lacks a complete constructor table"
    Nothing -> ioError (userError "bound JSON representation omitted its authenticated layout")
  assert (not (any isJsonOperation (Schema.programOperations jsonCarrier)))
    "bound JSON representation unexpectedly depends on executable JSON operations"
  (textCarrier, textConstructors) <- require "bound Text representation"
    (Projection.projectSelectedWithHostBindings [textRepresentation] selected)
  let retains representation admitted = all
        (\expected -> any ((== dataConName expected) . dataConName . issuedDataCon) admitted)
        (hostBindingRepresentationConstructors representation)
  assert (retains jsonRepresentation jsonConstructors
      && retains textRepresentation textConstructors
      && Schema.programJsonLayout textCarrier == Nothing)
    "bound host constructors were omitted or Text acquired JSON roles"
  putStrLn $ "bound_host_representation_projections json_layout_roles="
    ++ show (length . toList <$> Schema.programJsonLayout jsonCarrier)
    ++ " json_constructor_rows=" ++ show (length jsonConstructors)
    ++ " text_constructor_rows=" ++ show (length textConstructors)
  let selectionFor owner occurrences = Just (Set.fromList [ ordinal
        | (ordinal, (binding, _)) <- Prepared.preparedBindingsWithOrdinals owner
        , any ((`elem` occurrences) . occNameString . nameOccName . idName)
            (Projection.topBinders binding) ])
      selection = selectionFor prepared ["unrelated"]
  groups <- require "unrelated original group"
    (Projection.projectPreparedModuleGroupsSelected context prepared selection)
  plainGroups <- require "unrelated original group without authority"
    (Projection.projectPreparedModuleGroupsSelected plain prepared selection)
  assert (not (null groups) && groups == plainGroups)
    "unused JSON authority changed an original group's declarations or ordinals"
  hostGroups <- require "host original groups"
    (Projection.projectPreparedModuleGroupsSelected context prepared
      (selectionFor prepared ["hostValue"]))
  assert (length hostGroups == 1 && all
      ((/= Nothing) . Schema.projectedJsonLayout . Schema.projectedBody) hostGroups)
    "JSON host original group omitted authenticated roles"
  valueModule <- case filter ((== "Tidepool.Aeson.Value") . moduleNameString . moduleName . pmModule)
      (pprModules result) of
    [value] -> pure value
    _ -> ioError (userError "JSON demand fixture lacks its authenticated Value module")
  jsonGroups <- require "intrinsic original groups"
    (Projection.projectPreparedModuleGroupsSelected context valueModule
      (selectionFor valueModule ["encodeValue", "eitherDecodeValue"]))
  assert (length jsonGroups == 2 && all
      ((/= Nothing) . Schema.projectedJsonLayout . Schema.projectedBody) jsonGroups)
    "JSON intrinsic original groups omitted authenticated roles"
  mapM_ (\entry -> do
      program <- require entry (projectEntryWithJsonAuthority context result entry)
      assert (Schema.programJsonLayout program /= Nothing)
        (entry ++ ": omitted required JSON layout"))
    ["result", "encodeOnly", "decodeOnly", "hostValue", "polymorphicValue"]
  mapM_ (\entry -> do
      program <- require entry (projectEntryWithJsonAuthority context result entry)
      assert (any isJsonOperation (Schema.programOperations program))
        (entry ++ ": intrinsic regression fixture lacks JSON operations")) ["encodeOnly", "decodeOnly"]
  host <- require "host carrier" (projectEntryWithJsonAuthority context result "hostValue")
  assert (not (any isJsonOperation (Schema.programOperations host)))
    "host carrier regression fixture unexpectedly uses JSON operations"
  let nestedContext = context { Projection.projectionAuxiliaryRoots =
        [Schema.SymbolIdentity "main" "JsonAuthorityContract" "value" "nestedValue" Nothing] }
  nested <- require "nested JSON evidence" (project nestedContext (pprModules result))
  assert (Schema.programJsonLayout nested /= Nothing)
    "nested JSON type evidence omitted authenticated roles"
  assert (not (IntMap.null (Schema.typeGraphNodes (Schema.programTypes nested)))
      && not (any isJsonOperation (Schema.programOperations nested)))
    "nested type regression fixture unexpectedly requires JSON operations"
 where
  isJsonOperation declaration = case Schema.operationIdentity declaration of
    Schema.JsonDecodeIdentity{} -> True
    Schema.JsonEncodeIdentity -> True
    _ -> False

-- Separately loaded nominal evidence may use a different GHC Unique. The
-- roles must survive while the canonical physical declarations still agree.
verifyNominalJsonConstructorDemand :: FilePath -> IO ()
verifyNominalJsonConstructorDemand dir = do
  createDirectoryIfMissing True (dir </> "Tidepool" </> "Effects")
  writeRequestSiteFixture dir
  writeFile (dir </> "Tidepool" </> "Actor.hs") (unlines
    [ "{-# LANGUAGE DataKinds, ExplicitForAll #-}"
    , "module Tidepool.Actor where"
    , "import Tidepool.Internal.RequestSite (RequestSite)"
    , "{-# OPAQUE receive #-}"
    , "receive :: forall answer. String -> Maybe answer"
    , "receive _ = Nothing"
    , "{-# OPAQUE receiveSited #-}"
    , "receiveSited :: forall answer. RequestSite '[] answer -> String -> Maybe answer"
    , "receiveSited _ _ = Nothing"
    ])
  let source = dir </> "JsonNominalAnswer.hs"
  writeFile source (unlines
    [ "{-# LANGUAGE TypeApplications #-}"
    , "module JsonNominalAnswer where"
    , "import Tidepool.Aeson.Value (Value)"
    , "import Tidepool.Actor"
    , "answer :: Maybe Value"
    , "answer = receive @Value \"json\""
    ])
  result <- runPipelineSelected PreparedStg source [dir, "lib"]
  authority <- resolveJsonAuthority (prShippedSources (pprPipelineResult result)) (prHscEnv (pprPipelineResult result))
    >>= maybe (ioError (userError "nominal JSON fixture lacks authority")) pure
  let valueTyCons = [ tc | prepared <- pprModules result
        , Schema.TypeDeclaration tc _ _ _ <- IntMap.elems (TypePolicy.tgNodes (pmTypeGraph prepared))
        , occNameString (nameOccName (TC.tyConName tc)) == "Value" ]
  valueTyCon <- case valueTyCons of
    tc : _ -> pure tc
    [] -> ioError (userError "nominal JSON fixture lacks Value type evidence")
  context <- jsonProjectionContext authority result "JsonNominalAnswer" "answer"
  let newUnique = mkUnique 'z' 54322
      otherTyCon = valueTyCon
        { TC.tyConUnique = newUnique
        , TC.tyConName = setNameUnique (TC.tyConName valueTyCon) newUnique
        , TC.tyConNullaryTy = TyConApp otherTyCon [] }
      clone constructor = DC.mkDataCon (dataConName constructor) False
        (dataConName constructor) (DC.dataConSrcBangs constructor)
        [] [] [] (DC.dataConConcreteTyVars constructor) [] [] []
        (DC.dataConOrigArgTys constructor) (mkTyConApp otherTyCon []) NoPromInfo
        otherTyCon (DC.dataConTag constructor) [] (DC.dataConWorkId constructor)
        (case DC.dataConBoxer constructor of
          Nothing -> DC.NoDataConRep
          Just boxer -> DC.DCR (DC.dataConWrapId constructor) boxer
            (DC.dataConRepArgTys constructor) (DC.dataConRepStrictness constructor)
            (DC.dataConImplBangs constructor))
      replace prepared = prepared { preparedTypeGraph = (pmTypeGraph prepared)
        { Schema.typeGraphNodes = IntMap.map (\node -> case node of
            Schema.TypeDeclaration tc flags form restriction | tc == valueTyCon ->
              Schema.TypeDeclaration otherTyCon flags form restriction
            Schema.TypeConstructorTemplate con | DC.dataConTyCon con == valueTyCon ->
              Schema.TypeConstructorTemplate (clone con)
            _ -> node) (TypePolicy.tgNodes (pmTypeGraph prepared)) } }
      project modules = either (ioError . userError . show) pure
        (Projection.projectPreparedTarget context modules)
  assert (otherTyCon /= valueTyCon) "nominal JSON fixture did not change GHC identity"
  original <- project (pprModules result)
  separate <- project (map replace (pprModules result))
  assert (Schema.programJsonLayout original /= Nothing && original == separate)
    "equal nominal JSON constructor evidence lost canonical roles or declarations"

-- An O0 bytecode interface exposes a private helper that the prepared O2 body
-- removes. Importers must receive the prepared owner's interface, including on
-- a warm request where that owner comes from the compiler memo.
verifyPreparedPrivateImports :: IO ()
verifyPreparedPrivateImports = do
  let source = "test-prepared-stg/PreparedPrivateClient.hs"
      includes = ["test-prepared-stg"]
      check label result = case projectEntry result "PreparedPrivateClient" "result" Map.empty of
        Left failure -> ioError (userError (label ++ ": " ++ show failure))
        Right program -> assert
          (all ((/= "main") . Schema.symbolUnit . Schema.globalIdentity) (Schema.programGlobals program))
          (label ++ ": unresolved home implementation " ++ show (Schema.programGlobals program))
  direct <- runPipelineSelected PreparedStg source includes
  check "private TH dependency, direct" direct
  withResidentPipelineSelected includes $ \compile -> do
    cold <- compile PreparedStg mempty GeneralCompile Nothing source [] Nothing
    check "private TH dependency, cold" cold
    warm <- compile PreparedStg mempty GeneralCompile Nothing source [] Nothing
    check "private TH dependency, warm" warm
    assert (preparedShape cold == preparedShape warm)
      "warm private TH dependency changed prepared module shape"

verifyProjectionInterning :: FilePath -> IO ()
verifyProjectionInterning dir = do
  vertical <- runPipelineSelected PreparedStg "test-prepared-stg/M3Vertical.hs"
    ["test-prepared-stg"]
  let context = Projection.ProjectionContext
        { Projection.projectionProfile = "ghc-9.12-prepared-stg"
        , Projection.projectionToolchain = "ghc-9.12.2"
        , Projection.projectionTarget =
            Schema.TargetDescriptor Schema.X86_64 Schema.LittleEndian 64 64 "sysv64" []
        , Projection.projectionRetainedGenerations = mempty
        , Projection.projectionCurrentOriginals = mempty
        , Projection.projectionEntry = Schema.SymbolIdentity "main" "M3Vertical" "value" "result" Nothing
        , Projection.projectionAuxiliaryRoots = []
        , Projection.projectionFormattingAuthority = Nothing
        , Projection.projectionTimeAuthority = Nothing
        , Projection.projectionJsonAuthority = Nothing
        , Projection.projectionTextUnit = Nothing
        }
      project = Projection.projectPrepared context (pprModules vertical)
  program <- either (ioError . userError . show) pure project
  assert (length (Schema.programSignatures program) > 1
    && length (Schema.programGlobals program) > 1
    && length (Schema.programConstructors program) > 1
    && length (Schema.programOperations program) > 1)
    "interning fixture does not exercise distinct table insertions"
  repeated <- either (ioError . userError . show) pure project
  assert (encodeWireProgram program == encodeWireProgram repeated)
    "projection encoding was not deterministic"
  putStrLn ("interned table sizes (signatures/globals/constructors/operations): "
    ++ show (length (Schema.programSignatures program), length (Schema.programGlobals program),
      length (Schema.programConstructors program), length (Schema.programOperations program)))
  strictPlain <- writePlainConstructorEvidenceFixture dir
  effects <- getEnv "TIDEPOOL_TEST_EFFECTS_DIR"
  strictPlainResult <- runPipelineSelected PreparedStg strictPlain
    [dir, "lib", effects]
  verifyRepeatedConstructorEvidence strictPlainResult
  verifyGeneratedComponents context strictPlainResult
  putStrLn "projection interning: deterministic bytes and 16 constructor-conflict paths passed"

-- Use the same finalized Core for a separate whole-module CorePrep pass.
-- A complete HOME roster already uses the partition under test.
data FixturePreparation = FixturePreparation
  Prepared.HomePlan (Prepared.HomeUnit -> IO PreparedModule) PreparedModule

prepareFixture :: PreparedPipelineResult -> Prepared.PreparedSiteEnvironment -> String -> IO FixturePreparation
prepareFixture result sites owner = do
  let env = prHscEnv (pprPipelineResult result)
      location = recoveredLocation (recoveredFixtureInput owner result)
      original = finalizedFixtureOwner owner result
      plan = Prepared.homePlan original
      lower unit = Prepared.acquireHomeUnit sites env location Map.empty unit >>= Prepared.runPreparedModuleTask
  eager <- Prepared.prepareModuleWithSiteEnvironment sites env location Map.empty original
  pure (FixturePreparation plan lower eager)

verifyGeneratedComponents :: Projection.ProjectionContext -> PreparedPipelineResult -> IO ()
verifyGeneratedComponents context result = do
  let env = prHscEnv (pprPipelineResult result)
  sites <- resolvePreparedSiteEnvironment env
  fixture@(FixturePreparation plan lower eager) <- prepareFixture result sites "Tidepool.Effects.Core"
  let original = Prepared.homePlanOriginal plan
      groups = cg_binds (finalizedTidyGuts original)
      outline = Outline.finalizedCoreOutline original
      roots = ["$fEqKvError","$fShowKvError","$tcKvError"]
      select names = maybe (fail "generated component missing") pure
        (Outline.selectCoreComponents outline names)
      nameOf = occNameString . nameOccName . varName
      emitted names m = Set.fromList
        [index | (index,view) <- preparedBindingGroups m, (binding,_) <- pmBindings view
        , any ((`elem` names) . nameOf) (Projection.topBinders binding)]
  names <- mapM (\root -> case [varName b | b <- bindersOfBinds groups, nameOf b == root] of
    [name] -> pure name
    _ -> fail ("missing generated root " ++ root)) roots
  (needed,components) <- select names
  singles <- mapM (select . pure) names
  let selected = IntMap.unions . map Outline.fatComponentBindings
      ordinals = IntMap.keysSet . selected
      rows = selected components
  assert (needed > 0 && needed <= IntMap.size rows && IntMap.size rows < length groups
    && ordinals components == ordinals (concatMap snd singles))
    ("generated component selection changed with demand order: "
      ++ show (needed,IntMap.size rows,length groups))
  owners <- newOwnerInterfaceCache
  bodies <- newPreparedBodyCache
  subset <- prepareRecoveredBodies env owners bodies (pmModule eager) (IntMap.elems rows)
    >>= either (fail . show) pure
  let project m = sortByBinders <$> Projection.projectPreparedModuleGroupsSelected context m
        (Just (emitted roots m))
      sortByBinders = Map.fromList . map (\g -> (Schema.projectedBinders g,Schema.projectedBody g))
  expected <- either (fail . show) pure (project eager)
  actual <- either (fail . show) pure (project subset)
  requested <- forM names $ \name -> maybe (fail "unresolved generated HOME root") pure
    (Prepared.homeUnitForName plan name)
  let selectedUnits = Map.fromList [(Prepared.homeUnitKey unit,unit) | unit <- requested]
  assert (sum (map Prepared.homeUnitGroupCount (Map.elems selectedUnits)) == IntMap.size rows
      && Prepared.homePlanGroupCount plan == length groups)
    "generated HOME requests changed the canonical Core component cover"
  pieces <- mapM lower (Map.elems selectedUnits)
  case pieces of
    first : rest | Prepared.validateHomeUnits (first :| rest) -> pure ()
    _ -> fail "generated HOME preparations do not form a disjoint roster"
  projected <- Map.unions <$> mapM (either (fail . show) pure . project) pieces
  let issued = Set.fromList (map Schema.symbolOccurrence (concat (Map.keys expected)))
  assert (all ((`Set.member` issued) . Text.pack) roots && expected == actual && projected == expected)
    ("demand changed generated dictionary or reflection groups " ++ show (Map.keys actual,Map.keys expected))

  let duplicateFields = [(b,symbol)
        | b <- bindersOfBinds groups, nameOf b == "headBranch"
        , Just symbol <- [nameSymbolIdentity "value" (varName b)]]
  assert (length duplicateFields == 2
      && Set.fromList (map (Schema.symbolRecordParent . snd) duplicateFields)
        == Set.fromList [Just "OnBranch", Just "HeadChangeReceipt"])
    ("missing generated duplicate fields " ++ show (map snd duplicateFields))
  forM_ duplicateFields $ \(binder,symbol) -> do
    selectedField <- maybe (fail "parent-qualified field absent") pure (Prepared.homeUnitFor plan symbol)
    let key = Prepared.homeUnitKey selectedField
    assert (Just key == (Prepared.homeUnitKey <$> Prepared.homeUnitForName plan (varName binder))
        && isNothing (Prepared.homeUnitFor plan (symbol { Schema.symbolRecordParent = Nothing })))
      "an unqualified field label selected a generated component"
    field <- lower selectedField
    assert (Map.lookup (varName binder) (Projection.preparedTopIdentityBindings [field]) == Just symbol)
      "selected field lost its parent during preparation"
  putStrLn ("Effects.Core demanded/selected/all Core groups: " ++ show (needed,IntMap.size rows,length groups))
  verifyDisplayComponents context env outline fixture
  prepareFixture result sites "Tidepool.Inspection.Display" >>= verifyDisplayDictionaries context

-- The library compiled for this fixture includes the actual tuple family.
-- Select by dictionary type, so generated names cannot stand in for demand.
verifyDisplayDictionaries :: Projection.ProjectionContext -> FixturePreparation -> IO ()
verifyDisplayDictionaries context (FixturePreparation plan lower eager) = do
  let original = Prepared.homePlanOriginal plan
      dictionaries =
        [(binder,tc,length arguments)
        | binder <- bindersOfBinds (cg_binds (finalizedTidyGuts original)), isDFunId binder
        , (_,_,cls,[ty]) <- [tcSplitDFunTy (idType binder)]
        , occNameString (nameOccName (className cls)) == "Display"
        , Just (tc,arguments) <- [splitTyConApp_maybe ty]]
      tuples = [(binder,n) | (binder,tc,n) <- dictionaries, TC.isTupleTyCon tc, n >= 2]
      tupleNames = Set.fromList [varName binder | (binder,_) <- tuples]
      unitFor binder = maybe (fail "missing Display instance unit") pure
        (Prepared.homeUnitFor plan (Projection.preparedRootIdentity binder))
      assertOnly prepared expected = assert
        (Set.intersection tupleNames (Prepared.pmOriginalTopNames prepared) == Set.fromList expected)
        "Display demand included an unrelated tuple dictionary"
  (number,pair) <- case ([b | (b,tc,_) <- dictionaries, tc == intTyCon],[b | (b,2) <- tuples]) of
    ([number],[pair]) | length tuples > 2 -> pure (number,pair)
    _ -> fail ("missing real Display dictionary controls " ++ show (length dictionaries,map snd tuples))
  scalarUnit <- unitFor number
  tupleUnit <- unitFor pair
  scalar <- lower scalarUnit
  two <- lower tupleUnit
  assertOnly scalar []
  assertOnly two [varName pair]
  assert (Prepared.validateHomeUnits (scalar :| [two]))
    "Display growth mixed or aliased unrelated dictionaries"
  let project binder prepared = do
        let slots = Set.fromList [slot | (slot,(binding,_)) <- Prepared.preparedBindingsWithOrdinals prepared
              , elem (varName binder) (map varName (Projection.topBinders binding))]
        projected <- either (fail . show) pure
          (Projection.projectPreparedModuleGroupsSelected context prepared (Just slots))
        case projected of
          [group] -> pure (Schema.projectedBody group)
          _ -> fail "missing unique Display dictionary group"
  forM_ [(number,scalar),(pair,two)] $ \(binder,prepared) -> do
    actual <- project binder prepared
    expected <- project binder eager
    assert (actual == expected) "demand changed a Display dictionary body"
  putStrLn ("Display Int/pair/all Core groups, tuple dictionaries: " ++ show
    (Prepared.homeUnitGroupCount scalarUnit,Prepared.homeUnitGroupCount tupleUnit,
      Prepared.homePlanGroupCount plan,length tuples))

-- The hosted display path imports two nullary Console wrappers. Resolve
-- them from GHC's declarations, then replay incremental demand against the
-- same finalized Core through the production fat-interface component path.
verifyDisplayComponents :: Projection.ProjectionContext -> HscEnv
  -> Outline.CoreOutline FinalizedModule -> FixturePreparation -> IO ()
verifyDisplayComponents context env outline (FixturePreparation plan lower eager) = do
  let original = Prepared.homePlanOriginal plan
      guts = finalizedTidyGuts original
      owner = cg_module guts
      home = finalizedHomeModInfo original
      wrapper occurrence = case
          [(constructor,identifier)
          | tycon <- cg_tycons guts, TC.isDataTyCon tycon
          , occNameString (nameOccName (TC.tyConName tycon)) == "Console"
          , constructor <- TC.tyConDataCons tycon
          , occNameString (nameOccName (dataConName constructor)) == occurrence
          , Just identifier <- [DC.dataConWrapId_maybe constructor]] of
        [pair] -> pure pair
        _ -> fail ("missing generated Console wrapper for " ++ occurrence)
  (conA,a) <- wrapper "DisplayAllowanceWith"
  (conB,b) <- wrapper "DisplayExpansionInputWith"
  let roots = Map.fromList [(Projection.preparedRootIdentity binder,con)
              | (con,binder) <- [(conA,a),(conB,b)]]
      requested = Set.fromList [varName a,varName b]
      originalSlots = IntMap.fromList
        [(index, Projection.preparedRootIdentity binder)
        | (index,binding) <- zip [0..] (cg_binds guts), binder <- bindersOf binding
        , Set.member (varName binder) requested]
      eagerSlots = Set.fromList [index | (index,view) <- preparedBindingGroups eager
          , (binding,_) <- pmBindings view, binder <- Projection.topBinders binding
          , Set.member (varName binder) requested]
      bodyOf group = Schema.projectedBody group
      checkShape group = case (Schema.projectedBinders group, Schema.projectedBindings body,
              Schema.projectedConstructorReplies body) of
        ([symbol], [Schema.NonRecursive (Schema.TopBinding top
            (Schema.HeapBinding _ (Schema.Constructor slot@(Schema.ConstructorId raw) [])))],
            [(key,Schema.StaticReply _)])
          | Just con <- Map.lookup symbol roots, top == symbol, key == slot
          , decl : _ <- drop (fromIntegral raw) (Schema.projectedConstructors body)
          , Just constructor <- nameSymbolIdentity "constructor" (dataConName con) ->
              Schema.constructorSymbol (Schema.constructorIdentity decl) == constructor
                && null (Schema.constructorFieldReps decl) && null (Schema.projectedGlobals body)
        _ -> False
        where body = bodyOf group
  expected <- requireRight (Projection.projectPreparedModuleGroupsSelected context eager (Just eagerSlots))
  let byBinder = Map.fromList . map (\g -> (Schema.projectedBinders g,bodyOf g))
  assert (length expected == 2 && all checkShape expected && Map.size (byBinder expected) == 2)
    ("unexpected generated Console wrapper shapes " ++ show (map Schema.projectedBinders expected))
  let requireUnit symbol = maybe (fail ("missing Console unit for " ++ show symbol)) pure
        (Prepared.homeUnitFor plan symbol)
  homeWrappers <- forM [a,b] $ \wrapperId -> do
    unit <- requireUnit (Projection.preparedRootIdentity wrapperId)
    prepared <- lower unit
    assert (Prepared.homeUnitGroupCount unit == 1 && not (preparedUsesSiteAuthority prepared)
        && (varName <$> Prepared.preparedExpectedEntry prepared wrapperId) == Just (varName wrapperId)
        && Prepared.pmHomeUnit prepared == Just (Prepared.homeUnitKey unit))
      "a nullary Console wrapper pulled in an unrelated group or worker"
    pure prepared
  workerUnit <- maybe (fail "missing implicit worker selection") pure (Prepared.homeConstructorWorkers plan)
  forM_ [conA,conB] $ \constructor -> do
    let workerId = DC.dataConWorkId constructor
    selected <- requireUnit (Projection.preparedRootIdentity workerId)
    assert (Prepared.homeUnitKey selected == Prepared.ConstructorWorkers
        && Prepared.homeUnitKey workerUnit == Prepared.ConstructorWorkers
        && Prepared.homeUnitGroupCount selected == 0)
      "constructor work and wrapper evidence were conflated"
  workerBody <- lower workerUnit
  forM_ [conA,conB] $ \constructor -> do
    let workerId = DC.dataConWorkId constructor
    assert ((varName <$> Prepared.preparedExpectedEntry workerBody workerId) == Just (varName workerId))
      "constructor worker lost its declaring HOME entry"
  let workerRoster = Projection.preparedTopIdentityBindings [workerBody]
  homeGroups <- concat <$> mapM (requireRight . Projection.projectPreparedModuleGroups context) homeWrappers
  assert (Prepared.validateHomeUnits (workerBody :| homeWrappers) && preparedUsesSiteAuthority workerBody
      && length homeGroups == 2 && byBinder homeGroups == byBinder expected)
    "generated HOME worker authority or wrapper bodies disagree with eager preparation"
  captured <- captureFinalizedCore original >>= requireRight
  iface <- attachFinalizedCore env home (artifactBytes captured) >>= requireRight
  let attached = hscUpdateHPT (\hpt -> addToHpt hpt (moduleName owner) (home { hm_iface = iface })) env
      select cache ids = do
        let names = map varName ids
        (needed,parts) <- maybe (fail "generated wrapper absent from finalized outline") pure
          (Outline.selectCoreComponents outline names)
        selection <- Outline.lookupFatIfaceComponents attached cache owner names >>= \case
          Outline.FatIfaceComponents selected -> pure selected
          Outline.FatIfaceComponentsMissing reason -> fail (show reason)
          Outline.FatIfaceComponentsLoadFailure _ reason -> fail reason
        let rosters = map Outline.fatComponentOrdinals
            count = Set.size (Set.fromList names)
        assert (needed == count && length parts == count
            && Outline.fatSelectionDemandedGroupCount selection == count
            && Outline.fatSelectionPreparedGroupCount selection == count
            && rosters parts == rosters (Outline.fatSelectionComponents selection))
          ("generated wrapper outline changed at decoding " ++ show (needed,rosters parts,
             rosters (Outline.fatSelectionComponents selection)))
        pure selection
      independent = do
        owners <- newOwnerInterfaceCache
        bodies <- newPreparedBodyCache
        Prepared.newPreparedComponentUnitsPreparer attached owners bodies
      step acquire previous selection pending = do
        task <- acquire previous selection >>= requireRight
        let prior = maybe Map.empty Prepared.preparedComponentUnitRows previous
        assert (length (Prepared.preparedComponentTaskPending task) == pending
            && Map.isSubmapOfBy Prepared.samePreparedUnit prior (Prepared.preparedComponentTaskKnown task))
          "Console wrapper growth replaced a completed unit or rescheduled workers"
        result <- Prepared.runPreparedComponentTask task >>= requireRight
        Prepared.validatePreparedComponents result
        pure result
      inspect result = do
        let units = Map.elems (Prepared.preparedComponentUnitRows result)
            workers = [Prepared.preparedUnitModule unit | unit <- units
              , Prepared.PreparedUnitOrigin _ Prepared.ConstructorWorkers <- [Prepared.preparedUnitOrigin unit]]
        roster <- case workers of
          [worker] | preparedUsesSiteAuthority worker -> pure (Projection.preparedTopIdentityBindings [worker])
          _ -> fail "generated wrapper selection lost its authority-dependent worker unit"
        let components = [(anchor,unit) | unit <- units
              , Prepared.PreparedUnitOrigin _ (Prepared.OriginalComponent anchor) <- [Prepared.preparedUnitOrigin unit]]
        entries <- forM components $ \(anchor,unit) -> do
          let view = Prepared.preparedUnitModule unit
          assert (not (preparedUsesSiteAuthority view))
            "Console wrapper inherited unrelated workers' site authority"
          groups <- requireRight (Projection.projectPreparedModuleGroups context view)
          case groups of
            [group] | checkShape group, Schema.projectedOriginalOrdinal group == 0
                    , Just binder <- IntMap.lookup anchor originalSlots
                    , Schema.projectedBinders group == [binder] -> pure (Prepared.preparedUnitOrigin unit,group)
            _ -> fail ("unexpected Console component outputs " ++ show (map Schema.projectedBinders groups))
        pure (roster,Map.fromList entries)
      grow firstSelection both = do
        acquire <- independent
        first <- step acquire Nothing firstSelection 2
        grown <- step acquire (Just first) both 1
        (workers,single) <- inspect first
        (after,pair) <- inspect grown
        assert (not (Map.null workers) && workers == after && Map.size single == 1 && Map.isSubmapOf single pair)
          "Console demand growth changed worker identities or an issued wrapper"
        pure (after,single,pair)
  cache <- Outline.newFatIfaceCache
  onlyA <- select cache [a]
  onlyB <- select cache [b]
  both <- select cache [a,b]
  (workersA,firstA,fromA) <- grow onlyA both
  (workersB,firstB,fromB) <- grow onlyB both
  cold <- Outline.newFatIfaceCache
  joint <- select cold [b,a,b]
  owners <- newOwnerInterfaceCache
  bodies <- newPreparedBodyCache
  acquire <- Prepared.newPreparedComponentUnitsPreparer attached owners bodies
  completed <- step acquire Nothing joint 3
  (workers,full) <- inspect completed
  assert (workers == workersA && workers == workersB && workers == workerRoster && Map.size full == 2
      && Map.union firstA firstB == full && fromA == full && fromB == full
      && byBinder (Map.elems full) == byBinder expected)
    "generated Console wrapper identities, bodies or dependencies changed with demand history"
  -- Withhold the carrier's typed details but retain this exact original.
  -- Only the shared worker unit consumed that authority. Its old completion
  -- must not fill the pending slot, even with an unchanged owner and key.
  let carrier = mkModuleName "Tidepool.Internal.RequestSite"
  current <- maybe (fail "missing generated request carrier") pure (lookupHpt (hsc_HPT attached) carrier)
  let partial = current { hm_details = (hm_details current) { md_types = emptyTypeEnv } }
      changed = hscUpdateHPT (\hpt -> addToHpt hpt carrier partial) attached
      prior = Prepared.preparedComponentUnitRows completed
      workerKeys = [key | (key,unit) <- Map.toList prior
        , Prepared.PreparedUnitOrigin _ Prepared.ConstructorWorkers <- [Prepared.preparedUnitOrigin unit]]
  refresh <- Prepared.newPreparedComponentUnitsPreparer changed owners bodies
  replacement <- refresh (Just completed) joint >>= requireRight
  assert (map Prepared.preparedUnitTaskKey (Prepared.preparedComponentTaskPending replacement) == workerKeys
      && isLeft (Prepared.finishPreparedComponentTask replacement prior))
    "unavailable carrier kept stale workers or invalidated independent Console wrappers"
  refreshed <- Prepared.runPreparedComponentTask replacement >>= requireRight
  Prepared.validatePreparedComponents refreshed
  assert (and [Prepared.samePreparedUnit old new == (key `notElem` workerKeys)
              | (key,old) <- Map.toList prior, let new = Prepared.preparedComponentUnitRows refreshed Map.! key])
    "worker authority replacement changed independent Console components"
  putStrLn ("Effects.Core Console wrappers (demanded/selected/all Core, worker tops, emitted groups, global dependencies): "
    ++ show (Outline.fatSelectionDemandedGroupCount joint,Outline.fatSelectionPreparedGroupCount joint,
         length (cg_binds guts),Map.size workers,Map.size full,
         sum (map (length . Schema.projectedGlobals . bodyOf) (Map.elems full))))
  where
    requireRight :: Show failure => Either failure value -> IO value
    requireRight = either (fail . show) pure

writePlainConstructorEvidenceFixture :: FilePath -> IO FilePath
writePlainConstructorEvidenceFixture dir = do
  let strictOwned = dir </> "StrictOwned.hs"
      strictPlain = dir </> "StrictPlainMetadata.hs"
  writeFile strictOwned (unlines
    [ "{-# OPTIONS_GHC -O0 #-}"
    , "module StrictOwned where"
    , "data Automatic = Automatic !Int"
    , "data NoUnpack = NoUnpack {-# NOUNPACK #-} !Int"
    , "data ExplicitUnpack = ExplicitUnpack {-# UNPACK #-} !Int"
    ])
  writeFile strictPlain (strictMetadataSource "StrictPlainMetadata" False)
  pure strictPlain

strictMetadataSource :: String -> Bool -> String
strictMetadataSource modul quoted = unlines $
  [ "{-# LANGUAGE DataKinds, TypeApplications #-}" ] ++ quasiquoteLanguage quoted ++
  [ "module " ++ modul ++ " where"
  , "import StrictOwned"
  , "import Tidepool.Actor"
  , "import Control.Monad.Freer (Eff)"
  , "import Tidepool.Effects.Core (ActorLocal)"
  ] ++ quasiquoteBindings quoted ++
  [ "automatic :: Eff '[ActorLocal Maybe] Automatic"
  , "automatic = receive @Automatic @Maybe (\\_ -> error \"metadata handler is not invoked\")"
  , "noUnpack :: Eff '[ActorLocal Maybe] NoUnpack"
  , "noUnpack = receive @NoUnpack @Maybe (\\_ -> error \"metadata handler is not invoked\")"
  , "explicitUnpack :: Eff '[ActorLocal Maybe] ExplicitUnpack"
  , "explicitUnpack = receive @ExplicitUnpack @Maybe (\\_ -> error \"metadata handler is not invoked\")"
  ]

quasiquoteLanguage :: Bool -> [String]
quasiquoteLanguage False = []
quasiquoteLanguage True = ["{-# LANGUAGE QuasiQuotes #-}"]

quasiquoteBindings :: Bool -> [String]
quasiquoteBindings False = []
quasiquoteBindings True =
  [ "import Tidepool.Aeson.Value (Value)"
  , "import Tidepool.QQ (j)"
  , "quotedValue :: Value"
  , "quotedValue = [j|42|]"
  ]

-- | TH's bytecode provisioning must not change a constructor declared by an
-- unchanged home module.  The graph checks run after metadata preparation and
-- before projection or execution; the executable checks then compare the
-- declarations a shared prepared machine receives from ordinary and quoted
-- source.
verifyConstructorRepresentations :: FilePath -> IO ()
verifyConstructorRepresentations dir = do
  strictPlain <- writePlainConstructorEvidenceFixture dir
  let strictQuoted = dir </> "StrictQuotedMetadata.hs"
      scientificPlain = dir </> "ScientificPlain.hs"
      scientificQuoted = dir </> "ScientificQuoted.hs"
      scientificMetadataPlain = dir </> "ScientificMetadataPlain.hs"
      scientificMetadataQuoted = dir </> "ScientificMetadataQuoted.hs"
  writeFile strictQuoted (strictMetadataSource "StrictQuotedMetadata" True)
  writeFile scientificPlain (unlines
    [ "module ScientificPlain where"
    , "import Tidepool.Aeson.Scientific"
    , "result :: Scientific"
    , "result = scientific 42 0"
    ])
  writeFile scientificQuoted (unlines
    [ "{-# LANGUAGE QuasiQuotes #-}"
    , "module ScientificQuoted where"
    , "import Tidepool.Aeson.Value (Value)"
    , "import Tidepool.QQ (j)"
    , "result :: Value"
    , "result = [j|42|]"
    ])
  writeFile scientificMetadataPlain (scientificMetadataSource "ScientificMetadataPlain" False)
  writeFile scientificMetadataQuoted (scientificMetadataSource "ScientificMetadataQuoted" True)
  effects <- getEnv "TIDEPOOL_TEST_EFFECTS_DIR"
  let includes = [dir, "lib", effects]
  strictPlainResult <- runPipelineSelected PreparedStg strictPlain includes
  strictQuotedResult <- runPipelineSelected PreparedStg strictQuoted includes
  scientificPlainResult <- runPipelineSelected PreparedStg scientificPlain includes
  scientificQuotedResult <- runPipelineSelected PreparedStg scientificQuoted includes
  scientificMetadataPlainResult <- runPipelineSelected PreparedStg scientificMetadataPlain includes
  scientificMetadataQuotedResult <- runPipelineSelected PreparedStg scientificMetadataQuoted includes
  assertMetadataReps "Automatic" strictPlainResult strictQuotedResult
    ["IntRep"]
  assertMetadataReps "NoUnpack" strictPlainResult strictQuotedResult
    ["BoxedRep (Just Lifted)"]
  assertMetadataReps "ExplicitUnpack" strictPlainResult strictQuotedResult
    ["IntRep"]
  assertMetadataReps "Scientific" scientificMetadataPlainResult scientificMetadataQuotedResult
    ["BoxedRep (Just Lifted)", "IntRep"]
  verifyRepeatedConstructorEvidence strictPlainResult
  plainProgram <- project scientificPlainResult "ScientificPlain"
  quotedProgram <- project scientificQuotedResult "ScientificQuoted"
  plainDecl <- namedDeclaration "Scientific" plainProgram
  quotedDecl <- namedDeclaration "Scientific" quotedProgram
  assert (plainDecl == quotedDecl)
    ("Scientific constructor declaration changed across ordinary and quasiquoted source: "
      ++ show (Schema.constructorFieldReps plainDecl) ++ " /= "
      ++ show (Schema.constructorFieldReps quotedDecl))
  assert (Schema.constructorFieldReps plainDecl == [Schema.LiftedRefRep, Schema.IntRep 64])
    ("Scientific did not retain the canonical physical representation: "
      ++ show (Schema.constructorFieldReps plainDecl))
 where
  scientificMetadataSource modul quoted = unlines $
    [ "{-# LANGUAGE DataKinds, TypeApplications #-}" ] ++ quasiquoteLanguage quoted ++
    [ "module " ++ modul ++ " where"
    , "import Tidepool.Aeson.Value (Value)"
    , "import Tidepool.Actor"
    , "import Control.Monad.Freer (Eff)"
    , "import Tidepool.Effects.Core (ActorLocal)"
    ] ++ quasiquoteBindings quoted ++
    [ "result :: Eff '[ActorLocal Maybe] Value"
    , "result = receive @Value @Maybe (\\_ -> error \"metadata handler is not invoked\")"
    ]
  assertMetadataReps occurrence plain quoted expected = do
    let plainReps = typeGraphReps occurrence plain
        quotedReps = typeGraphReps occurrence quoted
    assert (plainReps == [expected])
      ("ordinary metadata did not retain " ++ occurrence ++ " representation: "
        ++ show plainReps)
    assert (quotedReps == plainReps)
      ("TH/QQ metadata changed " ++ occurrence ++ " representation: "
        ++ show plainReps ++ " /= " ++ show quotedReps)
  typeGraphReps occurrence result = nub
    [ map show (concatMap (maybe [] id . typePrimRep_maybe . scaledThing)
        (dataConRepArgTys constructor))
    | prepared <- pprModules result
    , Schema.TypeConstructorTemplate constructor <- IntMap.elems (TypePolicy.tgNodes (pmTypeGraph prepared))
    , dataConOccurrence constructor == occurrence
    ]
  scaledThing (Scaled _ ty) = ty
  dataConOccurrence constructor = occNameString (nameOccName (dataConName constructor))
  project result modul = case projectEntry result modul "result" mempty of
    Left failure -> ioError (userError ("Scientific projection failed: " ++ show failure))
    Right program -> pure program
  namedDeclaration occurrence program = case filter (hasOccurrence occurrence)
      (Schema.programConstructors program) of
    [declaration] -> pure declaration
    declarations -> ioError (userError ("expected one " ++ occurrence
      ++ " declaration, got " ++ show declarations))
  hasOccurrence occurrence declaration =
    Schema.symbolModule (Schema.constructorSymbol (Schema.constructorIdentity declaration)) == "Tidepool.Aeson.Scientific"
      && Schema.symbolOccurrence (Schema.constructorSymbol (Schema.constructorIdentity declaration)) == fromString occurrence

-- Independently construct conflicting GHC evidence at the shared projection
-- boundary. Equal GHC uniques are not proof of equal physical declarations.
verifyRepeatedConstructorEvidence :: PreparedPipelineResult -> IO ()
verifyRepeatedConstructorEvidence result = do
  let originals = [ con | prepared <- pprModules result
        , Schema.TypeConstructorTemplate con <- IntMap.elems (TypePolicy.tgNodes (pmTypeGraph prepared)), occNameString (nameOccName (dataConName con)) == "NoUnpack" ]
  original <- case originals of
    con : _ -> pure con
    [] -> ioError (userError "constructor collision fixture lacks NoUnpack evidence")
  let clone name sourceFields runtimeFields = case DC.dataConBoxer original of
        Nothing -> error "constructor collision fixture lacks a wrapper boxer"
        Just boxer -> DC.mkDataCon name False name (DC.dataConSrcBangs original)
          [] [] [] (DC.dataConConcreteTyVars original) [] [] [] sourceFields
          (DC.dataConOrigResTy original) NoPromInfo (DC.dataConTyCon original)
          (DC.dataConTag original) [] (DC.dataConWorkId original)
          (DC.DCR (DC.dataConWrapId original) boxer runtimeFields
            (DC.dataConRepStrictness original) (DC.dataConImplBangs original))
      name = dataConName original
      otherName = setNameUnique name (mkUnique 'z' 54321)
      fields = DC.dataConOrigArgTys original
      runtimeFields = DC.dataConRepArgTys original
      conflictingFields = [Scaled multiplicity wordPrimTy | Scaled multiplicity _ <- fields]
      replace pair prepared = prepared
        { preparedTypeGraph = Schema.TypeGraph
            (IntMap.unions [Schema.typeGraphNodes graph | graph <- copies])
            (IntMap.unions [Schema.typeGraphEdges graph | graph <- copies])
        , preparedPreparedSites = concat
            [ [site { psWireNode = shifted offset (psWireNode site)
                    , psInputNodes = map (shifted offset) (psInputNodes site)
                    , psSite = (psSite site)
                        { ysSite = ysSite (psSite site) + fromIntegral ordinal } }
                | site <- pmPreparedSites prepared]
            | (ordinal, offset) <- zip [0 :: Int ..] offsets ] }
       where
        graph = pmTypeGraph prepared
        stride = IntMap.size (TypePolicy.tgNodes graph)
        offsets = [ordinal * stride | ordinal <- [0 .. length pair - 1]]
        shifted offset (Schema.TypeNodeId raw) = Schema.TypeNodeId (raw + fromIntegral offset)
        copies = [Schema.TypeGraph
          (IntMap.fromAscList [(index + offset, case node of
            Schema.TypeConstructorTemplate con | con == original -> Schema.TypeConstructorTemplate replacement
            _ -> node) | (index, node) <- IntMap.toAscList (TypePolicy.tgNodes graph)])
          (IntMap.fromAscList [(index + offset, [(role, shifted offset child) | (role, child) <- children])
            | (index, children) <- IntMap.toAscList (TypePolicy.tgEdges graph)])
          | (offset, replacement) <- zip offsets pair]
      project pair = projectModulesWithAux
        (map (replace pair) (pprModules result))
        "StrictPlainMetadata" "noUnpack" [] mempty
      -- The whole-program checks below use generic graph lowering. Exercise
      -- the shared module plan separately, with the actual source owner's
      -- group and both physical occurrences in that group's selected evidence.
      plannedOrdinals = Set.fromList
        [ordinal | (ordinal, one) <- preparedBindingGroups target
        , (binding, _) <- pmBindings one
        , binder <- Projection.topBinders binding
        , site <- pmPreparedSites target, siteOwnedBy "noUnpack" site
        , varUnique binder == varUnique (psOwner site)]
      projectPlanned pair = Projection.projectPreparedModuleGroupsSelected context
        (replace pair target) (Just plannedOrdinals)
      target = case filter ((== "StrictPlainMetadata")
            . moduleNameString . moduleName . pmModule) (pprModules result) of
        [prepared] -> prepared
        prepared -> error ("constructor collision fixture expected one target module, got "
          ++ show (map (moduleNameString . moduleName . pmModule) prepared))
      replaceNominal occurrence replacement prepared = prepared { preparedTypeGraph = (pmTypeGraph prepared)
        { Schema.typeGraphNodes = IntMap.map (\node -> case node of
            Schema.TypeConstructorTemplate con
              | occNameString (nameOccName (dataConName con)) == occurrence ->
                  Schema.TypeConstructorTemplate replacement
            _ -> node) (TypePolicy.tgNodes (pmTypeGraph prepared)) } }
      siteOwnedBy occurrence site = occurrence `isInfixOf`
        Text.unpack (ysOrigin (psSite site))
      noUnpackRoot = case filter (siteOwnedBy "noUnpack") (pmPreparedSites target) of
        [site] -> psWireNode site
        sites -> error ("constructor collision fixture expected one noUnpack site, got "
          ++ show (length sites))
      graphModule bindingName replacement =
        let selected = filter (siteOwnedBy bindingName) (pmPreparedSites target)
            rooted = [ if bindingName == "automatic"
                then site { psWireNode = noUnpackRoot }
                else site
              | site <- selected ]
            reach = Projection.admitReachFacts (map (varUnique . psOwner) selected)
              [Projection.preparedModuleReachFacts context target] Projection.emptyPreparedReachability
            ownsSelected (binding, _) = any
              ((`elementOfUniqSet` Projection.reachedUniques reach) . varUnique)
              (Projection.topBinders binding)
        in (filterPreparedBindings ownsSelected (replaceNominal "NoUnpack" replacement target))
          { preparedPreparedSites = rooted
          , preparedSiteRejections = []
          }
      graphRoots = [varUnique (psOwner site) | site <- pmPreparedSites target
        , any (`siteOwnedBy` site) ["noUnpack", "automatic"]]
      sharedReach = Projection.admitReachFacts graphRoots
        (map (Projection.preparedModuleReachFacts context) (pprModules result))
        Projection.emptyPreparedReachability
      -- Select the actual cross-module body closure, preserving the compiler's
      -- intrinsic helper omission independently of each graph's type evidence.
      otherModules = [filterPreparedBindings (\(binding, _) ->
          any ((`elementOfUniqSet` Projection.reachedUniques sharedReach) . varUnique)
            (Projection.topBinders binding)
          && not (any (preparedRejectsIntrinsic prepared) (Projection.topBinders binding))) prepared
        | prepared <- pprModules result
        , moduleNameString (moduleName (pmModule prepared)) /= "StrictPlainMetadata"]
      bindingKey (binding, _) = sort (map (getKey . varUnique) (Projection.topBinders binding))
      bindingKeys = Set.fromList . map bindingKey . pmBindings
      -- The graphs retain independent type/site evidence but share the same
      -- genuine STG groups. Give each shared group one defining body.
      graphInputs first second =
        let firstGraph = graphModule "noUnpack" first
            secondGraph = graphModule "automatic" second
            defined = bindingKeys firstGraph
        in [firstGraph, filterPreparedBindings
            ((`Set.notMember` defined) . bindingKey) secondGraph]
      projectAcrossGraphs first second = Projection.projectPrepared context
        (otherModules ++ graphInputs first second)
      context = Projection.ProjectionContext
        { Projection.projectionProfile = "ghc-9.12-prepared-stg"
        , Projection.projectionToolchain = "ghc-9.12.2"
        , Projection.projectionTarget =
            Schema.TargetDescriptor Schema.X86_64 Schema.LittleEndian 64 64 "sysv64" []
        , Projection.projectionRetainedGenerations = mempty
        , Projection.projectionCurrentOriginals = mempty
        , Projection.projectionEntry = Schema.SymbolIdentity "main"
            (fromString "StrictPlainMetadata") "value" (fromString "noUnpack") Nothing
        , Projection.projectionAuxiliaryRoots = []
        , Projection.projectionFormattingAuthority = Nothing
        , Projection.projectionTimeAuthority = Nothing
        , Projection.projectionJsonAuthority = Nothing
        , Projection.projectionTextUnit = Nothing
        }
      rejects pair = case project pair of
        Left (Projection.InvalidPreparedIdentity detail) ->
          assert ("conflicting physical declarations" `Text.isInfixOf` detail)
            ("unexpected constructor rejection: " ++ show detail)
        outcome -> ioError (userError ("conflicting constructor evidence was not rejected: "
          ++ either show (const "accepted") outcome))
      rejectsPlanned pair = case projectPlanned pair of
        Left (Projection.InvalidPreparedIdentity detail) ->
          assert ("conflicting physical declarations" `Text.isInfixOf` detail)
            ("unexpected planned constructor rejection: " ++ show detail)
        outcome -> ioError (userError
          ("shared module plan accepted conflicting constructor occurrences: "
            ++ either show (const "accepted") outcome))
      rejectsAcrossGraphs first second = case projectAcrossGraphs first second of
        Left (Projection.InvalidPreparedIdentity detail) ->
          assert ("conflicting physical declarations" `Text.isInfixOf` detail)
            ("unexpected cross-graph constructor rejection: " ++ show detail)
        outcome -> ioError (userError
          ("conflicting constructor evidence in separate graphs was not rejected: "
            ++ either show (const "accepted") outcome))
  assert (not (Set.null (bindingKeys (graphModule "noUnpack" original)
    `Set.intersection` bindingKeys (graphModule "automatic" original))))
    "independent constructor graphs do not exercise a shared original binding group"
  assert (not (Set.null plannedOrdinals))
    "planned constructor conflict fixture selected no source-owner group"
  plannedCanonical <- either (ioError . userError . show) pure
    (projectPlanned [original, original])
  plannedEquivalent <- either (ioError . userError . show) pure
    (projectPlanned [original, clone otherName fields runtimeFields])
  assert (not (null plannedCanonical)
      && map encodeProjectedGroup plannedEquivalent == map encodeProjectedGroup plannedCanonical)
    "equivalent planned constructor occurrences changed group IDs, table order or CBOR"
  _ <- either (ioError . userError . show) pure (projectAcrossGraphs original original)
  canonical <- either (ioError . userError . show) pure (project [original, original])
  repeated <- either (ioError . userError . show) pure
    (project [original, clone otherName fields runtimeFields])
  assert (encodeWireProgram repeated == encodeWireProgram canonical)
    "equivalent constructor provenance changed IDs, table order or encoded bytes"
  mapM_ (\changed -> do
    rejects [original, changed]
    rejects [changed, original]
    rejectsPlanned [original, changed]
    rejectsPlanned [changed, original]
    rejectsAcrossGraphs original changed
    rejectsAcrossGraphs changed original)
    [ clone name conflictingFields conflictingFields
    , clone otherName conflictingFields conflictingFields
    , clone name fields conflictingFields
    , clone otherName fields conflictingFields
    ]
assertWireSite :: String -> Schema.SiteDelivery -> String -> [String]
  -> Either Projection.ProjectionError Schema.WireProgram -> IO ()
assertWireSite label delivery family inputs outcome = case outcome of
  Left failure -> ioError (userError (label ++ ": projection failed: " ++ show failure))
  Right program -> case Schema.programSites program of
    [site]
      | Schema.siteDelivery site == delivery
      , Just identity <- nominalSiteIdentity (Schema.programTypes program) (Schema.siteWire site)
      , Schema.symbolOccurrence identity == fromString family
      , map (fmap Schema.symbolOccurrence . nominalSiteIdentity (Schema.programTypes program))
          (Schema.siteInputs site) == map (Just . fromString) inputs -> pure ()
    sites -> ioError (userError (label ++ ": unexpected site evidence " ++ show sites
      ++ " in " ++ show (Schema.programTypes program)))

nominalSiteIdentity :: Schema.TypeGraph -> Schema.TypeNodeId -> Maybe Schema.SymbolIdentity
nominalSiteIdentity graph root = do
  body <- child root Schema.TypeBody
  declaration <- child body Schema.TypeHead
  case node declaration of
    Just (Schema.TypeDeclaration identity _ _ _) -> Just (Schema.typeSymbol identity)
    _ -> Nothing
 where
  node (Schema.TypeNodeId raw) = IntMap.lookup (fromIntegral raw) (Schema.typeGraphNodes graph)
  child (Schema.TypeNodeId raw) role = case
      [target | (actual, target) <- IntMap.findWithDefault [] (fromIntegral raw) (Schema.typeGraphEdges graph), actual == role] of
    [target] -> Just target
    _ -> Nothing

expectAuthoredParseFailure :: String -> FilePath -> IO result -> IO ()
expectAuthoredParseFailure label targetPath action = do
  outcome <- try (action >> pure ()) :: IO (Either SomeException ())
  case outcome of
    Left failure -> case (fromException failure :: Maybe SourceError) of
      Nothing -> throwIO failure
      Just sourceError -> do
        let diagnosticPaths =
              [ path
              | Diag { dFile = Just (path, _, _, _, _), dSeverity = DiagError }
                  <- diagsFromSourceError sourceError
              ]
        unless (targetPath `elem` diagnosticPaths) $
          ioError (userError
            (label ++ ": expected an authored parse diagnostic at " ++ targetPath
              ++ ", got " ++ show (diagsFromSourceError sourceError)))
    Right _ -> ioError (userError (label ++ ": expected authored source parse failure"))

main :: IO ()
main = runTests tests

tests :: TestTree
tests = testGroup "prepared-stg-pipeline"
  [ testCase "original constructor reply identities and type evidence" $
      withCaseScratch "constructor-reply-identity" runTypeEvidenceChecks
  , testCase "source and hydrated site nominal identities survive independent and body-only captures" $
      withCaseScratch "site-identity-parity" runTypeIdentityParityChecks
  , testCase "changed nested nominal ABI issues a distinct typed site identity" $
      withCaseScratch "nested-site-identity" runNestedTypeSiteIdentityCheck
  , testCase "recovered typed sites and intrinsic refusal" $
      withCaseScratch "recovered-typed-sites" verifyRecoveredTypedPreparation
  , testCase "local helpers with concrete site applications" $
      withCaseScratch "local-sites" verifyLocalSiteApplications
  , testCase "prepared products reuse unchanged site dependencies across cells" $
      withCaseScratch "prepared-cache-lifetime" verifyTypedPreparationCacheLifetime
  , testCase "site dependency histories refuse changed and newly available authority" $
      withCaseScratch "prepared-site-dependencies" verifySiteDependencyHistories
  , testCase "site private components preserve completed units across growth and authority replacement" $
      withCaseScratch "site-component-history" verifySiteComponentHistories
  , testCase "completed JSON origins survive virtual interfaces and refuse substitutions" $
      withCaseScratch "json-completed-origins" verifyCompletedJsonOrigins
  , testCase "JSON authority refuses dependency shadows" $
      withCaseScratch "json-authority" verifyJsonDependencyAuthority
  , testCase "original prepared pipeline and compiler authority" fullMain
  , testCase "native declaration opacity and scoped GHC reuse" $
      withCaseScratch "native-opacity" verifyNativeBoundary
  , testCase "prepared verb and sibling spelling preserves first match" verifyPreparedVerbSpelling
  , testCase "ordered alternatives preserve first match and fallback" verifyOrderedAlternatives
  , testCase "projection interning and constructor conflicts" $
      withCaseScratch "projection-interning" verifyProjectionInterning
  , testCase "module product interface roundtrip" $
      withCaseScratch "module-product-roundtrip" verifyModuleProductInterfaceRoundtrip
  , testCase "original product catalogue" $
      withCaseScratch "original-product-catalogue" verifyOriginalProductCatalogue
  ]

-- Compare the indexed lookups with the original schema-order string searches.
verifyPreparedVerbSpelling :: IO ()
verifyPreparedVerbSpelling = do
  let samples tag ownerOf occurrenceOf = concat
        [ let owner = ownerOf spec
              occurrence = occurrenceOf spec
              external offset unit modName occ = mkVanillaGlobal
                (mkExternalName (mkUnique tag (4 * index + offset))
                  (mkModule (stringToUnit unit) (mkModuleName modName)) occ noSrcSpan) boolTy
          in [ mkVanillaGlobal (mkSystemName (mkUnique tag (4 * index)) (mkVarOcc occurrence)) boolTy
             , external 1 "main" "Unrelated" (mkVarOcc occurrence)
             , external 2 "foreign" owner (mkTcOcc occurrence)
             , external 3 "main" owner (mkVarOcc occurrence)
             ]
        | (index, spec) <- zip [1..] sitedVerbs ]
      siblings = samples 's' vsSitedModule vsSitedName
      surfaces = samples 'v' vsModule vsName
      matches owner occurrence binder =
        let name = idName binder
        in occNameString (nameOccName name) == occurrence
          && fmap (moduleNameString . moduleName) (nameModule_maybe name) == Just owner
      sibling spec binder = not (isSystemName (idName binder))
        && matches (vsSitedModule spec) (vsSitedName spec) binder
      expected identifiers = Map.fromList
        [(verbKey spec, binder) | spec <- sitedVerbs, Just binder <- [find (sibling spec) identifiers]]
      group identifiers = Rec [(binder, Var binder) | binder <- identifiers]
  forM_ [[], take 7 siblings, siblings, reverse siblings] $ \identifiers ->
    assert (resolvePreparedSiblings [group identifiers] == expected identifiers)
      "sibling selection changed with module, namespace or unit collisions"
  forM_ (surfaces ++ siblings) $ \binder ->
    assert (lookupPreparedVerb binder == find (\spec -> matches (vsModule spec) (vsName spec) binder) sitedVerbs)
      "surface verb lookup disagreed with the defining module and occurrence"
  assert (resolvePreparedSiblings (group siblings : error "forced tail after all siblings") == expected siblings)
    "complete sibling lookup changed the selected binders"

-- Every control starts from actual GHC finalized output. The recovered body
-- cache receives its defining location/type context from that same output.
writeTypedPreparationFixture :: FilePath -> IO FilePath
writeTypedPreparationFixture dir = do
  writeRequestSiteFixture dir
  copyFile "test-prepared-stg/site-fixtures/TypedPreparationActor.hs"
    (dir </> "Tidepool" </> "Actor.hs")
  mapM_ (\name -> copyFile ("test-prepared-stg/site-fixtures" </> name ++ ".hs")
      (dir </> name ++ ".hs"))
    ["TypedPreparationOwner", "TypedPreparationPlain", "TypedPreparationEntry"]
  pure (dir </> "TypedPreparationEntry.hs")

preparedFixtureOwner :: String -> PreparedPipelineResult -> PreparedModule
preparedFixtureOwner name result = case filter
    ((== name) . moduleNameString . moduleName . pmModule) (pprModules result) of
  [owner] -> owner
  _ -> error ("missing prepared fixture owner " ++ name)

finalizedFixtureOwner :: String -> PreparedPipelineResult -> FinalizedModule
finalizedFixtureOwner name result = case Map.lookup (mkModuleName name) (pprFinalizedModules result) of
  Just owner -> owner
  Nothing -> error ("missing finalized fixture owner " ++ name)

recoveredFixtureInput :: String -> PreparedPipelineResult -> RecoveredModuleInput
recoveredFixtureInput name result = case
    [ms_location summary | ModuleNode _ summary <- mgModSummaries'
      (hsc_mod_graph (prHscEnv (pprPipelineResult result)))
    , ms_mod_name summary == mkModuleName name] of
  [location] -> RecoveredModuleInput (cg_module guts) location (cg_tycons guts) (cg_binds guts)
    (Map.fromList [(varName binder,binder) | binder <- bindersOfBinds (cg_binds guts)])
  _ -> error ("missing defining fixture location " ++ name)
  where guts = finalizedTidyGuts (finalizedFixtureOwner name result)

-- Only the site issuer sees this scratch. Lowering and constructor lookup use
-- the original context, so a live witness identifies a retained site input.
{-# NOINLINE prepareWithPrivateSiteScratch #-}
prepareWithPrivateSiteScratch :: PreparedPipelineResult -> IO (PreparedModule, Weak TmpFs)
prepareWithPrivateSiteScratch result = do
  let env = prHscEnv (pprPipelineResult result)
      input = recoveredFixtureInput "TypedPreparationOwner" result
      finalized = finalizedFixtureOwner "TypedPreparationOwner" result
  scratch <- initTmpFs >>= evaluate
  witness <- mkWeakPtr scratch Nothing
  sites <- resolvePreparedSiteEnvironment (env {hsc_tmpfs = scratch})
  prepared <- Prepared.prepareModuleWithSiteEnvironment sites env
    (Prepared.recoveredLocation input) Map.empty finalized >>= evaluate
  pure (prepared, witness)

verifyLocalSiteApplications :: FilePath -> IO ()
verifyLocalSiteApplications dir = do
  writeRequestSiteFixture dir
  let name = "LocalSiteCalls"
      target = dir </> "LocalSiteCalls.hs"
  copyFile "test-prepared-stg/site-fixtures/TypedPreparationActor.hs"
    (dir </> "Tidepool" </> "Actor.hs")
  copyFile "test-prepared-stg/site-fixtures/LocalSiteCalls.hs" target
  result <- runPipelineSelected PreparedStg target [dir]
  let env = prHscEnv (pprPipelineResult result)
      owner = preparedFixtureOwner name result
      original = finalizedFixtureOwner name result
      location = recoveredLocation (recoveredFixtureInput name result)
      interfaces = Map.map (hm_iface . finalizedHomeModInfo) (pprFinalizedModules result)
      context = fixtureProjectionContext name "inferred" [] mempty
      valid = ["concrete", "inferred", "varying", "partial", "closed", "nested", "rankPartial"]
      invalid = ["open", "mixed", "partlyOpen", "escape"]
      expected = sort (("LocalSiteCalls.closed", 1, "Int") :
        [("LocalSiteCalls." <> Text.pack entry, 0, "Bool") | entry <- valid])
      issued prepared = sort [(ysOrigin site, ysOrdinal site, stType (ysAnswer site))
        | site <- pmYieldSites prepared]
      requireRight :: Show failure => Either failure value -> IO value
      requireRight = either (fail . show) pure
  captured <- captureFinalizedCore original >>= requireRight
  decoded <- decodeFinalizedCore env (finalizedHomeModInfo original) location captured >>= requireRight
  recovered <- Prepared.acquirePreparedModule env location Map.empty decoded >>= Prepared.runPreparedModuleTask
  forM_ [owner, recovered] $ \prepared -> do
    let replaced = prepared : filter ((/= pmModule prepared) . pmModule) (pprModules result)
        project entry = projectModulesWithAux replaced name entry [] mempty
        products = Projection.projectOriginalHomeModuleProducts
          (pprNativeInputBasis result) env interfaces context mempty replaced
        published = Set.fromList
          [Schema.symbolOccurrence binder
          | (modul, Right groups) <- Projection.preparedModuleProductOutcomes products
          , modul == pmModule prepared, group <- groups, binder <- Schema.projectedBinders group]
        omissions entry =
          [Projection.omittedOriginalReason omission
          | (modul, failures) <- Projection.preparedModuleProductOmissions products
          , modul == pmModule prepared, omission <- failures
          , any ((== Text.pack entry) . Schema.symbolOccurrence)
              (Projection.omittedOriginalBinders omission)]
    assert (issued prepared == expected) ("unexpected local sites: " ++ show (issued prepared))
    homeSites <- requireRight (Projection.preparedModuleProductYieldSites products)
    assert (sortOn ysSite homeSites == sortOn ysSite (pmYieldSites prepared))
      ("HOME product changed the issued local sites: " ++ show homeSites)
    forM_ valid $ \entry -> do
      assert (Text.pack entry `Set.member` published)
        (entry ++ ": absent from HOME product: " ++ show (omissions entry))
      program <- requireRight (project entry)
      -- Each entry calls only its own sites. Compare lists to catch duplication
      -- as well as loss, and resolve wire types in the projected graph.
      let intended = sort
            [(ysSite site, ysOrigin site, ysOrdinal site, Schema.LiveReentry, Just (stType (ysAnswer site)), [])
            | site <- homeSites, ysOrigin site == "LocalSiteCalls." <> Text.pack entry]
          actual = sort
            [(Schema.siteId row, Schema.siteOrigin row, Schema.siteOrdinal row, Schema.siteDelivery row,
              Schema.symbolOccurrence <$> nominalSiteIdentity (Schema.programTypes program) (Schema.siteWire row),
              Schema.siteInputs row)
            | row <- Schema.programSites program]
      assert (actual == intended)
        (entry ++ ": projected sites " ++ show actual ++ ", expected " ++ show intended)
    forM_ invalid $ \entry -> do
      assertSiteRejection entry "result type is unresolved" (project entry)
      case omissions entry of
        [Projection.ProjectionFailed (Projection.RejectedTypedSite message)]
          | "result type is unresolved" `Text.isInfixOf` message -> pure ()
        other -> fail (entry ++ ": expected the HOME site rejection, got " ++ show other)
  assert (pmYieldSites owner == pmYieldSites recovered)
    "source and decoded retained Core issued different local site identities or metadata"

verifyRecoveredTypedPreparation :: FilePath -> IO ()
verifyRecoveredTypedPreparation dir = do
  source <- writeTypedPreparationFixture dir
  result <- runPipelineSelected PreparedStg source [dir]
  let env = prHscEnv (pprPipelineResult result)
      owner = preparedFixtureOwner "TypedPreparationOwner" result
  assert (length (pmYieldSites owner) == 1 && null (pmSiteRejections owner))
    "fresh valid control lacks its issued typed site"
  recovered <- prepareRecoveredModule env (recoveredFixtureInput "TypedPreparationOwner" result)
  assert (pmCoverage recovered == ExactBodySubset && preparedUsesSiteAuthority recovered
      && length (pmYieldSites recovered) == 1 && null (pmSiteRejections recovered)
      && not (null (pmPreparedSites recovered)))
    "recovered typed Core bypassed site/carrier elaboration"
  assert (map ysSite (pmYieldSites owner) == map ysSite (pmYieldSites recovered))
    "same original source and recovered Core issued different typed site identities"
  let replaced = recovered : filter
        ((/= pmModule recovered) . pmModule) (pprModules result)
  assertProjects "recovered unrelated entry" (projectModulesWithAux replaced "TypedPreparationOwner" "unrelated" [] mempty)
  assertProjects "recovered issued receive" (projectModulesWithAux replaced "TypedPreparationOwner" "answer" [] mempty)
  case projectEntry result "Tidepool.Actor" "receive" mempty of
    Left Projection.UnelaboratedCompilerIntrinsic{} -> pure ()
    other -> fail ("emitted unsited intrinsic definition escaped: "
      ++ either show (const "projected executable") other)
  assertProjects "unused intrinsic definition is omitted"
    (projectEntry result "TypedPreparationOwner" "unrelated" mempty)
  assertProjects "same occurrence in another original owner is ordinary code"
    (projectEntry result "TypedPreparationPlain" "receive" mempty)
  let context = fixtureProjectionContext "TypedPreparationOwner" "unrelated" [] mempty
      interfaces = Map.map (hm_iface . finalizedHomeModInfo) (pprFinalizedModules result)
      products = Projection.projectOriginalHomeModuleProducts (pprNativeInputBasis result) env interfaces context mempty
        (pprModules result)
      intrinsicRefused omission = case Projection.omittedOriginalReason omission of
        Projection.ProjectionFailed Projection.UnelaboratedCompilerIntrinsic{} -> True
        _ -> False
  assert (any (any intrinsicRefused . snd) (Projection.preparedModuleProductOmissions products))
    "original product emission did not omit its unelaborated intrinsic definition"
  verifyDetachedSites dir result

verifyDetachedSites :: FilePath -> PreparedPipelineResult -> IO ()
verifyDetachedSites dir result = do
  let env = prHscEnv (pprPipelineResult result)
      owner = preparedFixtureOwner "TypedPreparationOwner" result
  (dormant, scratch) <- prepareWithPrivateSiteScratch result
  performMajorGC >> performMajorGC
  live <- deRefWeak scratch
  assert (isNothing live)
    "dormant site evidence retained its request scratch"
  let units = hsc_unit_env env
      unrelated = mkModule (stringToUnit "other-package") (mkModuleName "Unused")
  external <- readIORef (euc_eps (ue_eps units))
  isolated <- newIORef external {eps_PIT = extendModuleEnv (eps_PIT external) unrelated
    (error "sibling lookup inspected an unrelated package interface")}
  current <- resolvePreparedSiteEnvironment
    (env {hsc_unit_env = units {ue_eps = ExternalUnitCache isolated}})
  assert (preparedUsesSiteAuthority dormant
      && map ysSite (pmYieldSites dormant) == map ysSite (pmYieldSites owner)
      && preparedSiteDependenciesMatch current Map.empty dormant
      && isJust (Prepared.pmRequestSiteTyCon dormant))
    "detached evidence failed to preserve the issued site and carrier"
  -- Keep the exact imported sibling while withholding its defining interface.
  -- Elaboration still succeeds, but the missing version cannot issue a key.
  let siblings = resolvePreparedSiblings
        (cg_binds (finalizedTidyGuts (finalizedFixtureOwner "Tidepool.Actor" result)))
      provider = mkModuleName "Tidepool.Actor"
      input = recoveredFixtureInput "TypedPreparationOwner" result
  assert (not (Map.null siblings) && preparedSiteDependenciesMatch current siblings dormant)
    "the imported sibling failed its complete authority control"
  removeFile (dir </> "Tidepool" </> "Actor.hs")
  finder <- initFinderCache
  private <- newIORef external
  let hidden = hscUpdateHPT (flip delFromHpt provider)
        (env {hsc_FC = finder, hsc_unit_env = units {ue_eps = ExternalUnitCache private}})
  missing <- resolvePreparedSiteEnvironment hidden
  unverifiable <- Prepared.prepareModuleWithSiteEnvironment missing env
    (Prepared.recoveredLocation input) siblings (finalizedFixtureOwner "TypedPreparationOwner" result)
  assert (map ysSite (pmYieldSites unverifiable) == map ysSite (pmYieldSites owner)
      && not (preparedSiteDependenciesMatch missing siblings dormant)
      && not (preparedSiteDependenciesEquivalent unverifiable unverifiable)
      && isNothing (preparedSiteDependencies unverifiable >>= Sites.preparedSiteDependencyKey))
    "a sibling without a selected interface issued reusable evidence"

verifyTypedPreparationCacheLifetime :: FilePath -> IO ()
verifyTypedPreparationCacheLifetime dir = do
  source <- writeTypedPreparationFixture dir
  withResidentPipelineSelected [dir] $ \compile -> do
    cold <- compile PreparedStg mempty GeneralCompile Nothing source [] Nothing
    warm <- compile PreparedStg mempty GeneralCompile Nothing source [] Nothing
    let plain = preparedFixtureOwner "TypedPreparationPlain"
        sited = preparedFixtureOwner "TypedPreparationOwner"
        finalized = finalizedTidyGuts . finalizedFixtureOwner "TypedPreparationOwner"
        identity :: a -> IO (StableName a)
        identity value = evaluate value >>= makeStableName
    assert (not (preparedUsesSiteAuthority (plain cold)) && preparedUsesSiteAuthority (sited cold))
      "owning typed census misclassified cache controls"
    coldPlain <- identity (plain cold)
    warmPlain <- identity (plain warm)
    coldSite <- identity (sited cold)
    warmSite <- identity (sited warm)
    coldCore <- identity (finalized cold)
    warmCore <- identity (finalized warm)
    assert (coldPlain == warmPlain) "intrinsic-free prepared memo was rebuilt"
    assert (coldSite == warmSite) "unchanged site authority rebuilt its prepared memo"
    assert (coldCore == warmCore) "unchanged authority replayed stable finalization"
    nextCell <- writeTypedPreparationNextCell dir
    next <- compile PreparedStg mempty GeneralCompile Nothing nextCell [] Nothing
    nextSite <- identity (sited next)
    assert (coldSite == nextSite) "an unrelated new cell invalidated original site authority"
    assert (pmYieldSites (sited cold) == pmYieldSites (sited next)
        && preparedSiteDependenciesEquivalent (sited cold) (sited next))
      "new-cell reuse changed compiler-issued site identities or consumed facts"
    owners <- newOwnerInterfaceCache
    bodies <- newPreparedBodyCache
    let env = prHscEnv (pprPipelineResult cold)
        input name = recoveredFixtureInput name cold
    mapM_ (\name -> do
        let recovered = input name
            iface = hm_iface (finalizedHomeModInfo (finalizedFixtureOwner name cold))
        context <- issueOwnerInterfaceContext iface (recoveredLocation recovered) Nothing $ \_ ->
          pure (recoveredTyCons recovered, recoveredEntries recovered)
        cacheOwnerInterface owners (recoveredModule recovered) context)
      ["TypedPreparationPlain", "TypedPreparationOwner"]
    request <- newPreparedBodyPreparer env owners bodies
    nextRequest <- newPreparedBodyPreparer env owners bodies
    let prepare current name = let recovered = input name in
          current (recoveredModule recovered) (recoveredBindings recovered)
            >>= either (fail . show) pure
    stable <- prepare request "TypedPreparationPlain" >>= identity
    stableAgain <- prepare nextRequest "TypedPreparationPlain" >>= identity
    scoped <- prepare request "TypedPreparationOwner" >>= identity
    scopedAgain <- prepare request "TypedPreparationOwner" >>= identity
    nextScoped <- prepare nextRequest "TypedPreparationOwner" >>= identity
    assert (stable == stableAgain) "intrinsic-free recovered body lost stable reuse"
    assert (scoped == scopedAgain && scoped == nextScoped)
      "recovered original with unchanged site authority lost cross-request reuse"

-- Independent old linear policy is the oracle; values carry separate issuer
-- payloads so equivalent observations must preserve the earliest actual value.
verifyOrderedAlternatives :: IO ()
verifyOrderedAlternatives = do
  let key (bucket,_,_) = bucket :: Maybe Int
      equivalent (a,x,_) (b,y,_) = a /= Nothing && a == b && x == y
      add known value = if any (equivalent value) known then known else known ++ [value]
      reference = foldl' add []
      indexed values = foldl' (\(known,count) value ->
        let (next,added) = Sites.insertOrderedAlternative equivalent (key value) value known
        in (next,count+added)) (Sites.emptyOrderedAlternatives,0) values
      alphabet = [(Just 0,0,10),(Just 0,0,11),(Just 0,1,12)
                 ,(Just 1,0,13),(Nothing,0,14)]
      histories = concat [sequence (replicate count alphabet) | count <- [0 .. 4]]
      same label expected actual = assert (expected == actual) label
      preferredReference = foldl' (\known value ->
        if key value == Nothing then if null known then [value] else known
        else if any (equivalent value) known then known
        else filter ((/= Nothing) . key) known ++ [value]) []
      preferredIndexed = foldl' (\known value -> fst (Sites.insertPreferredAlternative
        equivalent (key value /= Nothing) (key value) value known)) Sites.emptyOrderedAlternatives
  forM_ histories $ \history -> do
    let (actual,_) = indexed history
    same "indexed alternatives differ from the old linear first-match policy"
      (reference history) (Sites.orderedAlternatives actual)
    same "ordered count differs from retained values" (length (reference history))
      (Sites.orderedAlternativeCount actual)
    same "canonical fallback changed across a history"
      (preferredReference history) (Sites.orderedAlternatives (preferredIndexed history))
    forM_ [0 .. length history] $ \cut -> do
      let (left,_) = indexed (take cut history)
          (right,_) = indexed (drop cut history)
          (merged,_) = Sites.mergeOrderedAlternatives equivalent left right
          expected = foldl' add (reference (take cut history)) (reference (drop cut history))
      same "partitioned indexed merge changed completion order or first payload"
        expected (Sites.orderedAlternatives merged)
  -- Distinct constructions that eqType considers equivalent collide and still
  -- use the exact predicate. No type rendering or allocation identity is a key.
  let firstType = boolTy
      secondType = CastTy boolTy (mkNomReflCo (typeKind boolTy))
      typedEquivalent (bucket,ty,_) (bucket',ty',_) = bucket == bucket' && eqType ty ty'
      first = Sites.singletonOrderedAlternative (Just (7 :: Int)) (7 :: Int,firstType,101 :: Int)
      (typed,typedComparisons) = Sites.insertOrderedAlternative typedEquivalent (Just 7)
        (7,secondType,102) first
  assert (eqType firstType secondType && typedComparisons == 1
      && [payload | (_,_,payload) <- Sites.orderedAlternatives typed] == [101])
    "equal types constructed differently lost earliest collision-bucket reuse"
  let (differentType,differentComparisons) = Sites.insertOrderedAlternative typedEquivalent
        (Just 7) (7,wordPrimTy,103) typed
      (repeatedType,repeatComparisons) = Sites.insertOrderedAlternative typedEquivalent
        (Just 7) (7,secondType,104) differentType
  assert (not (eqType firstType wordPrimTy) && differentComparisons == 1
      && repeatComparisons == 1
      && [payload | (_,_,payload) <- Sites.orderedAlternativeCandidates 7 repeatedType] == [101,103])
    "type collision skipped exact refusal or changed earliest matching candidate"
  let (collisionOrder,_) = indexed [(Just 0,1,20),(Just 1,9,21),(Just 0,2,22)]
  assert (Sites.orderedAlternativeCandidates 0 collisionOrder == [(Just 0,1,20),(Just 0,2,22)]
      && null (Sites.orderedAlternativeCandidates 99 collisionOrder))
    "candidate bucket changed collision order or included unrelated values"
  let large = foldl' (\known bucket -> fst (Sites.insertOrderedAlternative
        (\_ _ -> error "disjoint merge compared payloads") (Just bucket)
        (error "indexed merge forced an unrelated payload" :: Int) known))
        Sites.emptyOrderedAlternatives [0 :: Int .. 8191]
  (largeMerged,largeComparisons) <- evaluate (Sites.mergeOrderedAlternatives
    (\_ _ -> error "disjoint merge compared payloads") Sites.emptyOrderedAlternatives large)
  assert (Sites.orderedAlternativeCount largeMerged == 8192 && largeComparisons == 0)
    "large disjoint merge lost values, forced payloads or accumulated comparison work"
  forM_ [1,2,4,8,16,32,64,128] $ \count -> do
    let distinct = [(Just n,n,n) | n <- [0 .. count-1]]
        collision = [(Just 0,n,n) | n <- [0 .. count-1]]
        (indexedDistinct,distinctComparisons) = indexed distinct
        (indexedCollision,collisionComparisons) = indexed collision
        linearComparisons = count * (count-1) `div` 2
    assert (Sites.orderedAlternatives indexedDistinct == reference distinct
        && distinctComparisons == 0
        && Sites.orderedAlternatives indexedCollision == reference collision
        && collisionComparisons == linearComparisons)
      "actual predicate counts failed cross-bucket/collision sensitivity controls"
    putStrLn ("ordered alternatives: values=" ++ show count
      ++ " distinct_bucket_comparisons=" ++ show distinctComparisons
      ++ " collision_comparisons=" ++ show collisionComparisons
      ++ " linear_reference_comparisons=" ++ show linearComparisons)
  putStrLn ("ordered alternatives: checked " ++ show (length histories)
    ++ " insertion/fallback histories and every two-part merge")

writeTypedPreparationNextCell :: FilePath -> IO FilePath
writeTypedPreparationNextCell dir = do
  let path = dir </> "TypedPreparationNextCell.hs"
  copyFile "test-prepared-stg/site-fixtures/TypedPreparationNextCell.hs" path
  pure path

-- The resolver sees real defining interfaces in each history. A prior product
-- remains held while later compilation publishes a changed authority context.
-- No interface fingerprint, declaring Id, or dependency observation is forged.
verifySiteDependencyHistories :: FilePath -> IO ()
verifySiteDependencyHistories dir = do
  let presentDir = dir </> "present"
      absentDir = dir </> "absent"
  createDirectory presentDir
  createDirectory absentDir
  source <- writeTypedPreparationFixture presentDir
  withResidentPipelineSelected [presentDir] $ \compile -> do
    first <- compile PreparedStg mempty GeneralCompile Nothing source [] Nothing
    let original = preparedFixtureOwner "TypedPreparationOwner" first
    assert (length (pmYieldSites original) == 1 && null (pmSiteRejections original))
      "dependency history lacks its genuine typed-site positive control"
    assertMatch "original resolved authority" first original True
    nextCell <- writeTypedPreparationNextCell presentDir
    -- This interface is visible but contributes no authority query to answer.
    appendFile (presentDir </> "TypedPreparationPlain.hs")
      "\nunrelatedVersion :: Int\nunrelatedVersion = 23\n"
    unrelated <- compile PreparedStg mempty GeneralCompile Nothing nextCell [] Nothing
    assertMatch "unqueried sibling module growth" unrelated original True
    let actorPath = presentDir </> "Tidepool" </> "Actor.hs"
    originalActor <- BS.readFile actorPath
    appendFile actorPath "\nsiblingVersion :: Int\nsiblingVersion = 29\n"
    changedSibling <- compile PreparedStg mempty GeneralCompile Nothing nextCell [] Nothing
    assertMatch "selected sibling original interface replacement" changedSibling original False
    assert (not (preparedSiteDependenciesEquivalent original
        (preparedFixtureOwner "TypedPreparationOwner" changedSibling)))
      "changed authority collapsed distinct retained alternatives"
    BS.writeFile actorPath originalActor
    restored <- compile PreparedStg mempty GeneralCompile Nothing source [] Nothing
    assertMatch "restored original sibling authority" restored original True
    let restoredPrepared = preparedFixtureOwner "TypedPreparationOwner" restored
    assert (preparedSiteDependenciesEquivalent original restoredPrepared)
      "restored authority fixture did not construct equivalent dependency observations"
    case (preparedSiteDependencies original, preparedSiteDependencies restoredPrepared) of
      (Just firstFacts, Just restoredFacts) -> assert
        (Sites.preparedSiteDependencyKey firstFacts == Sites.preparedSiteDependencyKey restoredFacts)
        "equivalent genuine authority observations entered different index buckets"
      _ -> fail "typed authority fixture lacks captured dependency observations"
    let carrierPath = presentDir </> "Tidepool" </> "Internal" </> "RequestSite.hs"
    carrier <- readUtf8Source carrierPath
    let replacedCarrier = Text.replace "(RequestSite, requestSiteIdentity)"
          "(RequestSite, requestSiteIdentity, replacementVersion)" carrier
    assert (replacedCarrier /= carrier) "carrier replacement control did not alter the authentic export"
    writeUtf8Source carrierPath (replacedCarrier
      <> Text.pack "\nreplacementVersion :: Int\nreplacementVersion = 31\n")
    changedCarrier <- compile PreparedStg mempty GeneralCompile Nothing source [] Nothing
    assertMatch "globally queried nominal owner replacement" changedCarrier original False
    assert (length (pmYieldSites (preparedFixtureOwner "TypedPreparationOwner" changedCarrier)) == 1)
      "changed nominal owner was refused instead of being freshly prepared"
    -- Keep authentic old EPS declarations beside the authentic new home
    -- interface, but withhold that home's typed details. This is missing load
    -- evidence, not evidence of absence and not authority for the old object.
    fork <- forkExactContext (prHscEnv (pprPipelineResult changedCarrier))
    let originalHome = finalizedHomeModInfo (finalizedFixtureOwner "Tidepool.Internal.RequestSite" first)
        currentHome = finalizedHomeModInfo (finalizedFixtureOwner "Tidepool.Internal.RequestSite" changedCarrier)
        carrierOwner = mi_module (hm_iface originalHome)
        ExternalUnitCache externalCell = ue_eps (hsc_unit_env fork)
        partialHome = currentHome
          { hm_details = (hm_details currentHome) { md_types = emptyTypeEnv } }
    modifyIORef' externalCell $ \external -> external
      { eps_PTE = plusTypeEnv (md_types (hm_details originalHome)) (eps_PTE external)
      , eps_PIT = extendModuleEnv (eps_PIT external) carrierOwner (hm_iface originalHome) }
    let partial = hscUpdateHPT (\homes -> addToHpt homes (moduleName carrierOwner) partialHome) fork
    unavailable <- prepareRecoveredModule partial (recoveredFixtureInput "TypedPreparationOwner" changedCarrier)
    environment <- resolvePreparedSiteEnvironment partial
    assert (null (pmYieldSites unavailable)
        && any (isInfixOf "missing RequestSite type authority" . srMessage) (pmSiteRejections unavailable)
        && not (preparedSiteDependenciesMatch environment Map.empty unavailable)
        && not (preparedSiteDependenciesEquivalent unavailable unavailable))
      "partial current home details authorized an older imported declaration"
    assert (case preparedSiteDependencies unavailable of
        Nothing -> True
        Just facts -> case Sites.preparedSiteDependencyKey facts of Nothing -> True; Just _ -> False)
      "unverifiable authority entered a reusable index bucket"
  absentSource <- writeTypedPreparationFixture absentDir
  copyFile "test-prepared-stg/site-fixtures/TypedPreparationActorWithoutSibling.hs"
    (absentDir </> "Tidepool" </> "Actor.hs")
  withResidentPipelineSelected [absentDir] $ \compile -> do
    missing <- compile PreparedStg mempty GeneralCompile Nothing absentSource [] Nothing
    let rejected = preparedFixtureOwner "TypedPreparationOwner" missing
    assert (null (pmYieldSites rejected)
        && any (isInfixOf "missing generated site-aware sibling" . srMessage) (pmSiteRejections rejected))
      "absent sibling control did not retain the typed preparation rejection"
    assert (case preparedSiteDependencies rejected of
        Just facts -> case Sites.preparedSiteDependencyKey facts of Just _ -> True; Nothing -> False
        Nothing -> False)
      "proven missing sibling was conflated with unverifiable authority"
    assertMatch "proven absent original sibling" missing rejected True
    copyFile "test-prepared-stg/site-fixtures/TypedPreparationActor.hs"
      (absentDir </> "Tidepool" </> "Actor.hs")
    available <- compile PreparedStg mempty GeneralCompile Nothing absentSource [] Nothing
    assertMatch "absent sibling becomes present" available rejected False
    let issued = preparedFixtureOwner "TypedPreparationOwner" available
    assert (length (pmYieldSites issued) == 1 && null (pmSiteRejections issued))
      "newly available original sibling did not receive fresh typed preparation"
  where
    assertMatch label result prepared expected = do
      environment <- resolvePreparedSiteEnvironment (prHscEnv (pprPipelineResult result))
      let siblings = Map.unions
            [resolvePreparedSiblings (cg_binds (finalizedTidyGuts finalized))
            | finalized <- Map.elems (pprFinalizedModules result)]
      assert (preparedSiteDependenciesMatch environment siblings prepared == expected)
        (label ++ ": wrong preparation dependency match")

withCaseScratch :: String -> (FilePath -> IO a) -> IO a
withCaseScratch name action = bracket temporary removePathForcibly action
  where
    temporary = do
      tmp <- getTemporaryDirectory
      (work, handle) <- openTempFile tmp ("tidepool-" ++ name)
      hClose handle
      removeFile work
      createDirectory work
      pure work

fullMain :: IO ()
fullMain = do
  let expectedSites =
        [ ("serve", DeliverLiveReentry, SelectedAnswer)
        , ("request", DeliverExitCellFill, SelectedAnswer)
        , ("requestWithProgress", DeliverExitCellFill, SelectedAnswer)
        ]
      actualSites =
        [ (vsName spec, vsDelivery spec, vsWireSource spec)
        | spec <- sitedVerbs
        , vsName spec `elem` map (\(name, _, _) -> name) expectedSites
        ]
  assert (sort actualSites == sort expectedSites)
    ("prepared delivery strategy drift: " ++ show actualSites)
  assert (all ((/= "requestWith") . vsName) sitedVerbs)
    "obsolete requestWith remains in the typed-site registry"
  let normalized = stripNospecSpine
        (Var nospecId, [Type boolTy, Var nospecId, Type boolTy])
  assert (case normalized of
    (Var _, [Type ty]) -> eqType ty boolTy
    _ -> False) "nospec normalization discarded a remaining type argument"
  withCaseScratch "prepared-stg-pipeline" $ \dir -> do
      verifyCompilerReuse dir
      verifyPreparedScope dir
      let dep = dir </> "Dep.hs"
          effectsDir = dir </> "Tidepool" </> "Effects"
          effects = dir </> "Tidepool" </> "Actor.hs"
          requestDir = dir </> "Tidepool" </> "Actors" </> "Internal"
          requestModule = requestDir </> "Agent.hs"
          replyDir = dir </> "Tidepool" </> "Agent" </> "Reply"
          replyInternal = replyDir </> "Internal.hs"
          currentRequestTarget = dir </> "CurrentRequestSiteExpr.hs"
          dormantRequestTarget = dir </> "DormantRequestExpr.hs"
          hiddenRequestTool = dir </> "HiddenRequestTool.hs"
          activeRequestTarget = dir </> "ActiveRequestExpr.hs"
          laterRequestTarget = dir </> "LaterRequestSiteExpr.hs"
          changedRequestTarget = dir </> "ChangedRequestSiteExpr.hs"
          siteTarget = dir </> "SiteExpr.hs"
          partialRequestTarget = dir </> "PartialRequestExpr.hs"
          polySiteTarget = dir </> "PolySiteExpr.hs"
          target = dir </> "Expr.hs"
          validTarget = unlines
            [ "module Expr where"
            , "import Dep"
            , "data Packed = Packed !Int !Char"
            , "embeddedNul :: String"
            , "embeddedNul = \"left\\0right\""
            , "result :: Int"
            , "result = case Packed 41 'x' of Packed n _ -> helper n + length embeddedNul"
            ]
      writeRequestSiteFixture dir
      createDirectoryIfMissing True effectsDir
      createDirectoryIfMissing True requestDir
      createDirectoryIfMissing True replyDir
      let originalDep = unlines
            [ "module Dep where"
            , "helper :: Int -> Int"
            , "helper x = x + 1"
            ]
      writeFile dep originalDep
      writeFile effects (unlines
        [ "{-# LANGUAGE ExplicitForAll #-}"
        , "{-# LANGUAGE TypeApplications #-}"
        , "{-# LANGUAGE DataKinds #-}"
        , "module Tidepool.Actor where"
        , "import Tidepool.Internal.RequestSite (RequestSite)"
        , "{-# OPAQUE receive #-}"
        , "receive :: forall a. String -> Maybe a"
        , "receive _ = Nothing"
        , "{-# OPAQUE receiveSited #-}"
        , "receiveSited :: forall a. RequestSite '[] a -> String -> Maybe a"
        , "receiveSited _ _ = Nothing"
        ])
      writeFile requestModule (unlines
        [ "{-# LANGUAGE ExplicitForAll #-}"
        , "{-# LANGUAGE DataKinds #-}"
        , "module Tidepool.Actors.Internal.Agent where"
        , "import Tidepool.Internal.RequestSite (RequestSite)"
        , "import Data.Kind (Type)"
        , "import Tidepool.Agent.Reply.Internal (ResponseResult)"
        , "keepResponseResultAuthority :: Maybe (ResponseResult Bool)"
        , "keepResponseResultAuthority = Nothing"
        , "{-# OPAQUE request #-}"
        , "request :: forall result input (effs :: Type). input -> Maybe result"
        , "request = requestSited (error \"unavailable carrier\")"
        , "{-# OPAQUE requestSited #-}"
        , "requestSited :: forall result input (effs :: Type). RequestSite '[input, ResponseResult result] result -> input -> Maybe result"
        , "requestSited _ _ = Nothing"
        ])
      writeFile replyInternal (unlines
        [ "{-# LANGUAGE ExplicitForAll #-}"
        , "{-# LANGUAGE KindSignatures #-}"
        , "{-# LANGUAGE DataKinds #-}"
        , "module Tidepool.Agent.Reply.Internal where"
        , "import Tidepool.Internal.RequestSite (RequestSite)"
        , "import Data.Kind (Type)"
        , "data ResponseResult a = ResponseResult a"
        , "data RequestScope (input :: Type) (result :: Type) = RequestScope"
        , "data Eff (effs :: Type) (value :: Type) = Eff value"
        , "{-# OPAQUE currentRequest #-}"
        , "currentRequest :: forall input result effs. Eff effs (RequestScope input result)"
        , "currentRequest = currentRequestSited (error \"unavailable carrier\")"
        , "{-# OPAQUE currentRequestSited #-}"
        , "currentRequestSited :: forall input result effs. RequestSite '[input, result, ResponseResult result] (RequestScope input result) -> Eff effs (RequestScope input result)"
        , "currentRequestSited _ = Eff RequestScope"
        ])
      writeFile currentRequestTarget (unlines
        [ "{-# LANGUAGE TypeApplications #-}"
        , "module CurrentRequestSiteExpr where"
        , "import Tidepool.Agent.Reply.Internal"
        , "typedRequest :: Eff Bool (RequestScope Int Char)"
        , "typedRequest = currentRequest @Int @Char @Bool"
        ])
      writeFile laterRequestTarget (unlines
        [ "{-# LANGUAGE TypeApplications #-}"
        , "module LaterRequestSiteExpr where"
        , "import Tidepool.Agent.Reply.Internal"
        , "typedRequest :: Eff Bool (RequestScope Int Char)"
        , "typedRequest = currentRequest @Int @Char @Bool"
        ])
      writeFile hiddenRequestTool (unlines
        [ "{-# LANGUAGE TypeApplications #-}"
        , "module HiddenRequestTool (tool) where"
        , "import Tidepool.Agent.Reply.Internal"
        , "tool :: Eff Bool (RequestScope Int Char)"
        , "tool = currentRequest @Int @Char @Bool"
        ])
      writeFile dormantRequestTarget (unlines
        [ "module DormantRequestExpr where"
        , "import HiddenRequestTool ()"
        , "unrelated :: Int"
        , "unrelated = 1"
        ])
      writeFile activeRequestTarget (unlines
        [ "module ActiveRequestExpr where"
        , "import HiddenRequestTool (tool)"
        , "active = tool"
        ])
      writeFile changedRequestTarget (unlines
        [ "{-# LANGUAGE TypeApplications #-}"
        , "module ChangedRequestSiteExpr where"
        , "import Tidepool.Agent.Reply.Internal"
        , "typedRequest :: Eff Bool (RequestScope Int Char)"
        , "typedRequest = currentRequest @Int @Char @Bool"
        , "marker :: Int"
        , "marker = generationMarker"
        ])
      verifyPreparedPrivateImports
      withCaseScratch "constructor-representations" verifyConstructorRepresentations
      writeFile target validTarget
      writeFile siteTarget (unlines
        [ "{-# LANGUAGE TypeApplications #-}"
        , "module SiteExpr where"
        , "import Tidepool.Actor"
        , "typedSite :: Maybe Bool"
        , "typedSite = receive @Bool \"prepared\""
        ])
      writeFile polySiteTarget (unlines
        [ "{-# LANGUAGE RankNTypes #-}"
        , "{-# LANGUAGE ScopedTypeVariables #-}"
        , "{-# LANGUAGE TypeApplications #-}"
        , "module PolySiteExpr where"
        , "import Tidepool.Actor"
        , "polyHelper :: forall a. String -> Maybe a"
        -- Fully applied to a computed argument, so the simplifier cannot
        -- eta-reduce it to a partial, unelaborated verb occurrence.
        , "polyHelper label = receive @a (label ++ \"!\")"
        , "{-# OPAQUE polyHelper #-}"
        , "polyNested :: forall a. Bool -> String -> Maybe a"
        , "polyNested flag label = if flag then receive @a label else Nothing"
        , "{-# NOINLINE polyNested #-}"
        , "unrelated :: Int"
        , "unrelated = 42"
        -- A verb passed as a value has no site of its own.
        , "applyVerb :: (forall a. String -> Maybe a) -> Maybe Bool"
        , "applyVerb verb = verb \"first-class\""
        , "{-# NOINLINE applyVerb #-}"
        , "firstClass :: Maybe Bool"
        , "firstClass = applyVerb receive"
        , "usesHelper :: Maybe Bool"
        , "usesHelper = polyHelper @Bool \"helper\""
        , "usesNested :: Maybe Bool"
        , "usesNested = polyNested @Bool True \"nested\""
        ])
      writeFile partialRequestTarget (unlines
        [ "{-# LANGUAGE TypeApplications #-}"
        , "module PartialRequestExpr where"
        , "import Tidepool.Actors.Internal.Agent"
        , "partialRequest :: Char -> Maybe Bool"
        , "partialRequest = request @Bool @Char @String"
        ])

      direct <- runPipelineSelected PreparedStg target [dir]
      assertProductionFacts direct
      let directShape = preparedShape direct
      assert (map fst directShape == ["Dep", "Expr"])
        ("direct prepared modules lost context: " ++ show directShape)
      siteDirect <- runPipelineSelected PreparedStg siteTarget [dir]
      currentRequestDirect <- runPipelineSelected PreparedStg currentRequestTarget [dir]
      laterRequestDirect <- runPipelineSelected PreparedStg laterRequestTarget [dir]
      let currentRequestEvidence = preparedEvidence "CurrentRequestSiteExpr" currentRequestDirect
          laterRequestEvidence = preparedEvidence "LaterRequestSiteExpr" laterRequestDirect
      assert (case currentRequestEvidence of
                (inventory, [site]) -> "currentRequestSited" `isInfixOf` inventory
                  && ysOrigin site == "CurrentRequestSiteExpr.typedRequest"
                  && map stType (ysInputs site) == ["Int", "Char", "ResponseResult Char"]
                _ -> False)
        ("currentRequest must resolve its exact generated sibling: "
          ++ show currentRequestEvidence
          ++ "; rejections=" ++ show [srMessage rejection
            | prepared <- pprModules currentRequestDirect
            , rejection <- pmSiteRejections prepared])
      let (siteInventory, directSites) = preparedEvidence "SiteExpr" siteDirect
      assert (case filter ((== "SiteExpr.typedSite") . ysOrigin) directSites of
                [site] -> "receiveSited" `isInfixOf` siteInventory
                  && show (ysSite site) `isInfixOf` siteInventory
                _ -> False)
        "typed site was not elaborated before preparation"
      partialRequestDirect <- runPipelineSelected PreparedStg partialRequestTarget [dir]
      assertWireSite "direct value-partial request site" Schema.ExitCellFill "Bool"
        ["Char", "ResponseResult"]
        (projectEntry partialRequestDirect "PartialRequestExpr" "partialRequest" mempty)
      assert (case snd (preparedEvidence "PartialRequestExpr" partialRequestDirect) of
        [site] -> stType (ysAnswer site) == "Bool" && map stType (ysInputs site) == ["Char", "ResponseResult Bool"]
        _ -> False) "partial request must retain its concrete result and input types"
      -- Open result types reject only when executable projection reaches them.
      polyDirect <- runPipelineSelected PreparedStg polySiteTarget [dir]
      assertProjects "unrelated top beside a polymorphic site helper"
        (projectEntry polyDirect "PolySiteExpr" "unrelated" mempty)
      assertSiteRejection "reachable polymorphic site helper" "result type is unresolved"
        (projectEntry polyDirect "PolySiteExpr" "usesHelper" mempty)
      assertSiteRejection "reachable polymorphic site under a prepared case" "result type is unresolved"
        (projectEntry polyDirect "PolySiteExpr" "usesNested" mempty)
      assertProjects "retained polymorphic site helper is linked, not executed"
        (projectEntry polyDirect "PolySiteExpr" "usesHelper"
          (Map.singleton (Schema.SymbolIdentity "main" "PolySiteExpr" "value" "polyHelper" Nothing) 1))
      assertSiteRejection "verb used as a first-class value" "result type is unresolved"
        (projectEntry polyDirect "PolySiteExpr" "firstClass" mempty)
      withResidentPipelineSelected [dir] $ \compileSite -> do
        requestCold <- compileSite PreparedStg mempty GeneralCompile Nothing currentRequestTarget [] Nothing
        assert (preparedEvidence "CurrentRequestSiteExpr" requestCold == currentRequestEvidence)
          "resident cold currentRequest site differs from direct"
        dormantRequest <- compileSite PreparedStg mempty GeneralCompile Nothing dormantRequestTarget [] Nothing
        assert (all ((/= "HiddenRequestTool") . fst) (preparedShape dormantRequest))
          "dormant import unexpectedly reached the hidden request tool"
        activeRequest <- compileSite PreparedStg mempty GeneralCompile Nothing activeRequestTarget [] Nothing
        let hiddenModules = [prepared | prepared <- pprModules activeRequest
              , moduleNameString (moduleName (pmModule prepared)) == "HiddenRequestTool"]
        assert (case hiddenModules of
                  [hidden] -> null (pmSiteRejections hidden)
                  _ -> False)
          ("cached nonreachable tool retained a missing-sibling site rejection: "
            ++ show [srMessage rejection | hidden <- hiddenModules
              , rejection <- pmSiteRejections hidden])
        siteCold <- compileSite PreparedStg mempty GeneralCompile Nothing siteTarget [] Nothing
        siteWarm <- compileSite PreparedStg mempty GeneralCompile Nothing siteTarget [] Nothing
        assert (preparedEvidence "SiteExpr" siteCold == (siteInventory, directSites))
          "resident cold typed-site evidence differs from direct"
        assert (preparedEvidence "SiteExpr" siteWarm == (siteInventory, directSites))
          "resident warm typed-site evidence differs from direct"
        partialRequestResident <- compileSite PreparedStg mempty GeneralCompile Nothing partialRequestTarget [] Nothing
        assertProjects "resident value-partial request site"
          (projectEntry partialRequestResident "PartialRequestExpr" "partialRequest" mempty)
        siteRecovered <- compileSite PreparedStg mempty GeneralCompile Nothing siteTarget [] Nothing
        assert (preparedEvidence "SiteExpr" siteRecovered == (siteInventory, directSites))
          "resident compiler did not recover after a partial recognized site"
        requestLater <- compileSite PreparedStg mempty GeneralCompile Nothing laterRequestTarget [] Nothing
        assert (preparedEvidence "LaterRequestSiteExpr" requestLater == laterRequestEvidence)
          "fresh consumer lost currentRequest sibling after another target"
        appendFile replyInternal (unlines
          [ "{-# OPAQUE generationMarker #-}"
          , "generationMarker :: Int"
          , "generationMarker = 1"
          ])
        requestChanged <- compileSite PreparedStg mempty GeneralCompile Nothing changedRequestTarget [] Nothing
        let (changedInventory, changedSites) = preparedEvidence "ChangedRequestSiteExpr" requestChanged
        assert ("generationMarker" `isInfixOf` changedInventory
          && "currentRequestSited" `isInfixOf` changedInventory
          && length changedSites == 1)
          ("changed sibling provider source was not recompiled for a fresh consumer: "
            ++ show ("generationMarker" `isInfixOf` changedInventory,
              "currentRequestSited" `isInfixOf` changedInventory,
              length changedSites))

      -- Use the production forall/dictionary shape with an open effect row.
      copyFile "test-prepared-stg/site-fixtures/Core.hs" effects
      let constrainedTarget = dir </> "ConstrainedSites.hs"
      copyFile "test-prepared-stg/site-fixtures/ConstrainedSites.hs" constrainedTarget
      constrained <- runPipelineSelected PreparedStg constrainedTarget [dir]
      let (_, constrainedSites) = preparedEvidence "ConstrainedSites" constrained
      assert (length constrainedSites == 5 && all ((/= 0) . ysSite) constrainedSites)
        ("partial, open-row, higher-order and nospec-wrapped constrained sites must each elaborate once: "
          ++ show constrainedSites)
      mapM_ (\entry -> assertProjects ("constrained " ++ entry)
        (projectEntry constrained "ConstrainedSites" entry mempty))
        ["partial", "wrapped", "higherOrder", "openTail", "openEta", "unrelated"]
      assertSiteRejection "unresolved constrained partial site" "result type is unresolved"
        (projectEntry constrained "ConstrainedSites" "unresolved" mempty)
      writeFile dep (unlines
        [ "{-# LANGUAGE CPP #-}"
        , "module Dep where"
        , "#include \"Value.h\""
        , "helper :: Int -> Int"
        , "helper x = x + VALUE"
        ])
      let header = dir </> "Value.h"
      writeFile header "#define VALUE 1\n"
      withResidentPipelineSelected [dir] $ \compileCpp -> do
        before <- compileCpp PreparedStg mempty GeneralCompile Nothing target [] Nothing
        warm <- compileCpp PreparedStg mempty GeneralCompile Nothing target [] Nothing
        assert (preparedEvidence "Dep" before == preparedEvidence "Dep" warm)
          "unchanged CPP module changed its prepared result"
        writeFile header "#define VALUE 2\n"
        after <- compileCpp PreparedStg mempty GeneralCompile Nothing target [] Nothing
        assert (preparedEvidence "Dep" before /= preparedEvidence "Dep" after)
          "resident memo reused stale Core after an included header changed"
      writeFile dep originalDep

      writeFile target "module Expr where\nresult =\n"
      expectAuthoredParseFailure "direct prepared" "main/Expr.hs" $
        runPipelineSelected PreparedStg target [dir]
      writeFile target validTarget

      withResidentPipelineSelected [dir] $ \compile -> do
        cold <- compile PreparedStg mempty GeneralCompile Nothing target [] Nothing
        warm <- compile PreparedStg mempty GeneralCompile Nothing target [] Nothing
        assert (preparedShape cold == directShape)
          "resident cold prepared output differs from direct output"
        assert (preparedShape warm == directShape)
          ("resident warm prepared output did not retain module results: "
            ++ show (preparedShape warm) ++ " /= " ++ show directShape)
        assert (allPreparedEvidence cold == allPreparedEvidence direct)
          "resident cold prepared facts differ from direct output"
        assert (allPreparedEvidence warm == allPreparedEvidence direct)
          "resident warm prepared facts differ from direct output"

        writeFile target "module Expr where\nresult =\n"
        expectAuthoredParseFailure "resident prepared" "main/Expr.hs" $
          compile PreparedStg mempty GeneralCompile Nothing target [] Nothing
        writeFile target validTarget
        recovered <- compile PreparedStg mempty GeneralCompile Nothing target [] Nothing
        assert (preparedShape recovered == directShape)
          "resident compiler did not recover after a request-local failure"

writeRequestSiteFixture :: FilePath -> IO ()
writeRequestSiteFixture dir = do
  createDirectoryIfMissing True (dir </> "Tidepool" </> "Internal")
  copyFile "lib/Tidepool/Internal/RequestSite.hs"
    (dir </> "Tidepool" </> "Internal" </> "RequestSite.hs")

-- Fixture source has the same UTF-8 contract as the compiler input.
readUtf8Source :: FilePath -> IO Text.Text
readUtf8Source path = do
  bytes <- BS.readFile path
  either (ioError . userError . ((path ++ ": invalid UTF-8: ") ++) . show)
    pure (TextEncoding.decodeUtf8' bytes)

writeUtf8Source :: FilePath -> Text.Text -> IO ()
writeUtf8Source path = BS.writeFile path . TextEncoding.encodeUtf8
