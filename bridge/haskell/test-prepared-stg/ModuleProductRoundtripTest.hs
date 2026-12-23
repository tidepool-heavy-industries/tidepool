{-# LANGUAGE OverloadedStrings #-}
{-# LANGUAGE PatternSynonyms #-}

module ModuleProductRoundtripTest
  ( verifyModuleProductInterfaceRoundtrip, verifyOriginalProductCatalogue ) where

import Tidepool.GhcPipeline (pprNativeInputBasis)
import Tidepool.PreparedStg.Internal (PreparedModule(..))
import Control.Exception (bracket, try)
import Control.Monad ((>=>), forM_, unless, when)
import Control.Monad.IO.Class (liftIO)
import Crypto.Hash.SHA256 qualified as SHA256
import Data.ByteString qualified as BS
import Data.Map.Strict qualified as Map
import Data.Maybe (isJust, isNothing)
import Data.Set qualified as Set
import Data.Text qualified as T
import Data.Word (Word32)
import GHC
  ( backend, ms_location, getSession, getSessionDynFlags, ms_mod, ms_textual_imps, unLoc
  , noBackend
  , parseModule, runGhc, setSession, setSessionDynFlags, typecheckModule )
import GHC.Driver.Env
  ( hsc_HPT, hsc_FC, hsc_home_unit, hsc_dflags, hsc_mod_graph )
import GHC.Driver.Session (GhcLink(..), ghcLink, importPaths, targetProfile)
import GHC.Iface.Binary (CompressionIFace(..), TraceBinIFace(..), writeBinIface)
import GHC.Iface.Recomp.Flags (fingerprintDynFlags, fingerprintOptFlags)
import GHC.Iface.Recomp.Binary (putNameLiterally)
import GHC.Iface.Recomp (MaybeValidated(..), checkOldIface)
import GHC.Stg.Syntax qualified as Stg
import GHC.Types.Id (idName)
import GHC.Types.Name (nameOccName)
import GHC.Types.Name.Occurrence (occNameString)
import GHC.Types.Unique (getKey)
import GHC.Types.Unique.FM (sizeUFM)
import GHC.Types.Var (varUnique)
import GHC.Types.Var.Set (emptyDVarSet)
import GHC.Types.Unique.Set (nonDetEltsUniqSet)
import GHC.Unit.Finder (addHomeModuleToFinder)
import GHC.Unit.Home.ModInfo (HomeModInfo(..), lookupHpt)
import GHC.Unit.Module (Module, mkModuleName, moduleNameString, moduleUnit)
import GHC.Unit.Module.Graph (ModuleGraphNode(..), mgModSummaries', mkModuleGraph)
import GHC.Unit.Module.ModIface (mi_extra_decls, mi_final_exts, mi_flag_hash, mi_opt_hash)
import GHC.Unit.Types (moduleName, unitString, GenWithIsBoot(..))
import Language.Haskell.Syntax.ImpExp (IsBootInterface(..))
import System.Directory (copyFile, createDirectoryIfMissing, getFileSize, renameFile)
import System.Environment (lookupEnv, setEnv, unsetEnv)
import System.FilePath ((</>), takeDirectory)
import Numeric (showHex)
import Tidepool.CompilerExecution (withCompilerExecutor, serialCompilerExecutionGrant)
import Tidepool.CompilerRequest (PreviewOriginalDependenciesUnavailable, requirePreviewProjection)
import Tidepool.RequestCompletion (finishCompletion)
import Tidepool.ExtractUtil (getLibdir)
import Tidepool.ExecutionProjection
  ( ProjectionContext(..), ProjectionError(..), ProjectedGroup(..), ProjectedGroupBody(..)
  , projectPreparedModuleGroups, projectPreparedModuleGroupsSelected, topBinders
  , projectOriginalHomeModuleProducts, projectSelectedOriginalHomeGroups, preparedModuleProductOutcomes
  , prepareHomeIndex, preparedModuleReachFacts, preparedRootIdentity, projectedGroupWire
  , indexedHomeNames, preparedTopIdentityBindings, preparedSeedUniques
  , projectCachedOriginalWithTops, lookupCachedOriginalWithTops
  , assembleOriginalProducts, assembleOriginalHomeIndex, extendPrivateHomeIndex
  , freezeOriginalProjectionCache, thawOriginalProjectionCache, mergeOriginalProjectionSnapshots
  , rawProjectionObservation
  , beginSupportSelection, supportSymbols, extendSupportSelection, finishSupportSelection
  , OriginalProjectionCache, IndexedOriginal, indexedOriginalRaw, settleOriginalHomeModuleProducts
  , PreparedModuleProducts, OriginalGroupOmission(..), OriginalGroupOmissionReason(..)
  , preparedModuleProductOmissions, preparedModuleProductConstructors
  , prepareHomeSelection, prepareTargetHomeSelection, homeRecoveryBasis
  , PreparedReachability(..), indexedPreparedSeedUniques, admitReachFacts
  , projectPreparedPackageProjection, packageProjectionGlobals, packageProjectionDemandSeeds
  , prepareProjection, projectSelected )
import Tidepool.ExecutionSchema qualified as Schema
import Tidepool.ExactHydration
  ( ExactIfaceArtifact(..), freshExactContext, readExactIfaceArtifacts, hydrateExactScope, newOriginalInterfaceArtifacts
  , noCheckedValueImports, noGeneratedScaffoldImports, projectExactLexicalGraph, exactInterfaceSummary )
import Tidepool.GhcPipeline
  ( prHscEnv, PipelineSelection(..), PreparedPipelineResult, pprPipelineResult, pprModules
  , pprProductInterfaces, pprFinalizedModules, pprFrozenSiblings
  , pprAcceptedCandidates, runPipelineSelected )
import Tidepool.PreparedSites (SiteRejection(..))
import Tidepool.PreparedStg (pmModule, pmBindings, pmSiteRejections, preparedBindingGroups, filterPreparedBindings, newPreparedBodyCache, freezePreparedBodyCache)
import Tidepool.PreparedStg qualified as Prepared
import Tidepool.RetainedUnfoldings (scopeRetainedSummaryHscEnv)
import Tidepool.ModuleCandidates (candidateModule)
import Tidepool.Test.GenuineCandidate
  ( FixtureCompilerInput(..), captureCompilerFixture, writeGenuineCandidateManifestFor )
import Tidepool.CompilerProducts qualified as Products
import Tidepool.StageNativeInventory qualified as Inventory

-- Exercise the skinny interface retained for a prepared defining module,
-- then import it from a new GHC session with its source absent.
verifyModuleProductInterfaceRoundtrip :: FilePath -> IO ()
verifyModuleProductInterfaceRoundtrip work = do
  let a = work </> "ModuleProductA.hs"
      b = work </> "ModuleProductB.hs"
      hi = work </> "ModuleProductA.hi"
      tamperedHi = work </> "ModuleProductA.tampered.hi"
      name = mkModuleName "ModuleProductA"
  copyFile "test-prepared-stg/ModuleProductA.hs" a
  copyFile "test-prepared-stg/ModuleProductB.hs" b
  ordinary <- runPipelineSelected PreparedStg b [work]
  unless (Map.null (pprProductInterfaces ordinary)) $
    ioError (userError "ordinary prepared compilation retained product interfaces")
  result <- runPipelineSelected (PreparedProducts Nothing) b [work]
  let prepared = [module_ | module_ <- pprModules result
                          , moduleNameString (moduleName (pmModule module_))
                              == "ModuleProductA"]
      producer = prHscEnv (pprPipelineResult result)
      consumerSummaries = [summary | ModuleNode _ summary <- mgModSummaries' (hsc_mod_graph producer)
                                   , moduleNameString (moduleName (ms_mod summary)) == "ModuleProductB"]
  moduleA <- case prepared of
    [value] | not (null (pmBindings value)) -> pure value
    _ -> ioError (userError "prepared product omitted ModuleProductA definitions")
  let context = ProjectionContext
        { projectionProfile = "ghc-9.12-prepared-stg"
        , projectionToolchain = "ghc-9.12.2"
        , projectionTarget = Schema.TargetDescriptor Schema.X86_64
            Schema.LittleEndian 64 64 "sysv64" []
        , projectionRetainedGenerations = mempty
        , projectionCurrentOriginals = mempty
        , projectionEntry = Schema.SymbolIdentity "main" "ModuleProductA"
            "value" "produce" Nothing
        , projectionAuxiliaryRoots = []
        , projectionFormattingAuthority = Nothing
        , projectionTimeAuthority = Nothing
        , projectionJsonAuthority = Nothing
        , projectionTextUnit = Nothing
        }
  groups <- either (ioError . userError . show) pure
    (projectPreparedModuleGroups context moduleA)
  case [ binder | (binding, _) <- pmBindings moduleA
                , binder <- topBinders binding ] of
    binder : _ -> case projectPreparedModuleGroups context (moduleA
      { preparedSiteRejections = SiteRejection binder "rejected group site"
          : pmSiteRejections moduleA }) of
      Left (RejectedTypedSite "rejected group site") -> pure ()
      outcome -> ioError (userError ("group projection admitted rejected site: "
        ++ show outcome))
    [] -> ioError (userError "module product has no top binder for rejection test")
  unless (length groups >= 2) $
    ioError (userError "module product omitted second STG group")
  unless (any ((>= 2) . length . projectedBinders) groups) $
    ioError (userError "module product split a recursive STG group")
  let selectedOrdinal = projectedOriginalOrdinal (groups !! 1)
  selected <- either (ioError . userError . show) pure
    (projectPreparedModuleGroupsSelected context moduleA
      (Just (Set.singleton selectedOrdinal)))
  unless (selected == [groups !! 1]) $
    ioError (userError "demand selection renumbered an original STG group")
  let produceGroups =
        [ group | group <- groups
        , any ((== "produce") . Schema.symbolOccurrence) (projectedBinders group) ]
      otherBinders = Set.fromList
        [ binder | group <- groups
        , not (any ((== "produce") . Schema.symbolOccurrence) (projectedBinders group))
        , binder <- projectedBinders group ]
  unless (case produceGroups of
      [group] -> any ((`Set.member` otherBinders) . Schema.globalIdentity)
        (projectedGlobals (projectedBody group))
      _ -> False) $
    ioError (userError ("cross-group dependency was not projected as a global: "
      ++ show [ (map Schema.symbolOccurrence (projectedBinders group),
                   map (Schema.symbolOccurrence . Schema.globalIdentity)
                     (projectedGlobals (projectedBody group)))
              | group <- groups ]))
  iface <- case Map.lookup name (pprProductInterfaces result) of
    Just value -> pure value
    Nothing -> ioError (userError "prepared product omitted ModuleProductA interface")
  let sourceSummaries = [summary | ModuleNode _ summary <- mgModSummaries' (hsc_mod_graph producer)
                                 , moduleNameString (moduleName (ms_mod summary)) == "ModuleProductA"]
  case sourceSummaries of
    [summary] -> do
      unless ("Prelude" `elem` map (moduleNameString . unLoc . snd) (ms_textual_imps summary)) $
        ioError (userError "GHC summary omitted implicit Prelude import")
      let moduleEnvironment = scopeRetainedSummaryHscEnv summary producer
      flagHash <- fingerprintDynFlags moduleEnvironment (ms_mod summary) putNameLiterally
      optHash <- fingerprintOptFlags (hsc_dflags moduleEnvironment) putNameLiterally
      unless (flagHash == mi_flag_hash (mi_final_exts iface)
        && optHash == mi_opt_hash (mi_final_exts iface)) $
        ioError (userError "stored interface options differ from producing GHC flags")
      checked <- checkOldIface moduleEnvironment summary (Just iface)
      unless (case checked of UpToDateItem _ -> True; OutOfDateItem _ _ -> False) $
        ioError (userError "scoped recompilation rejected freshly produced interface")
    _ -> ioError (userError "source summary absent for interface flag probe")
  unless (Map.member (mkModuleName "ModuleProductB") (pprProductInterfaces result)) $
    ioError (userError "product mode omitted the leaf module interface")
  skinny <- case lookupHpt (hsc_HPT producer) name of
    Just hmi -> pure (hm_iface hmi)
    Nothing -> ioError (userError "prepared HPT omitted ModuleProductA interface")
  unless (case mi_extra_decls iface of Nothing -> True; _ -> False) $
    ioError (userError "home product interface retained defining Core")
  unless (case mi_extra_decls skinny of Nothing -> True; _ -> False) $
    ioError (userError "prepared HPT retained defining Core")
  writeBinIface (targetProfile (hsc_dflags producer)) QuietBinIFace
    NormalCompression hi iface
  productSize <- getFileSize hi
  unless (productSize > 0) $
    ioError (userError "module product interface was empty")
  digest <- SHA256.hash <$> BS.readFile hi
  copyFile hi tamperedHi
  BS.appendFile tamperedHi (BS.singleton 0)
  tampered <- SHA256.hash <$> BS.readFile tamperedHi
  unless (tampered /= digest) $
    ioError (userError "paired interface digest did not change with bytes")
  let hex = concatMap (\byte -> let s = showHex byte "" in replicate (2 - length s) '0' ++ s)
      manifest = work </> "module-candidates.cbor"
  -- Capture the cold result once at its original authored target. The existing
  -- Rust owner certifies these originals and publishes A's candidate; no
  -- structural packet or fabricated package descriptor grants reuse authority.
  capture <- captureCompilerFixture (FixtureCompilerInput work b [work]) result
  writeGenuineCandidateManifestFor ["ModuleProductA"] work capture
  hydratedCompile <- runPipelineSelected (PreparedProducts (Just manifest)) b [work]
  unless (map candidateModule (pprAcceptedCandidates hydratedCompile) == ["ModuleProductA"]
    && all ((/= "ModuleProductA") . moduleNameString . moduleName . pmModule)
       (pprModules hydratedCompile)) $
    ioError (userError "same-transaction candidate was not reused without source preparation")
  originalA <- BS.readFile a
  BS.appendFile a "\n-- changed source invalidates candidate\n"
  changedCompile <- runPipelineSelected (PreparedProducts (Just manifest)) b [work]
  unless (null (pprAcceptedCandidates changedCompile)
    && any ((== "ModuleProductA") . moduleNameString . moduleName . pmModule)
       (pprModules changedCompile)) $
    ioError (userError "changed candidate source did not compile afresh")
  BS.writeFile a originalA
  renameFile a (work </> "ModuleProductA.hidden")

  libdir <- getLibdir
  runGhc (Just libdir) $ do
    flags <- getSessionDynFlags
    _ <- setSessionDynFlags flags
      { importPaths = [work], backend = noBackend, ghcLink = NoLink }
    fresh <- liftIO . freshExactContext =<< getSession
    let artifact = ExactIfaceArtifact
          (unitString (moduleUnit (pmModule moduleA)))
          "ModuleProductA" hi (concatMap (\byte ->
            let s = showHex byte "" in replicate (2 - length s) '0' ++ s)
            (BS.unpack digest)) []
    -- Metadata refusal precedes every path read, including for duplicate
    -- module names whose advertised units differ.
    let unreadable = artifact { exactPath = error "preflight attempted an interface read" }
        otherUnit = unreadable { exactUnit = "other-unit" }
    duplicate <- liftIO $ readExactIfaceArtifacts fresh [unreadable, otherUnit]
    unless (case duplicate of Left "duplicate exact interface owner" -> True; _ -> False) $
      liftIO $ ioError (userError "same module name in distinct units was not refused before reading")
    incomplete <- liftIO $ readExactIfaceArtifacts fresh
      [unreadable { exactRequirements = [("other-unit", "ModuleProductA")] }]
    unless (case incomplete of Left "incomplete exact interface dependency closure" -> True; _ -> False) $
      liftIO $ ioError (userError "dependency closure ignored its exact unit or read before preflight")
    readResult <- liftIO $ readExactIfaceArtifacts fresh [artifact]
    loaded <- case readResult of
      Right [item] -> pure item
      Left reason -> liftIO $ ioError (userError reason)
      _ -> liftIO $ ioError (userError "exact hydration did not return one module")
    tamperedResult <- liftIO $ readExactIfaceArtifacts fresh
      [artifact { exactPath = tamperedHi }]
    unless (case tamperedResult of Left _ -> True; Right _ -> False) $
      liftIO $ ioError (userError "tampered exact interface was admitted")
    leafIface <- case Map.lookup (mkModuleName "ModuleProductB") (pprProductInterfaces result) of
      Just value -> pure value
      Nothing -> liftIO $ ioError (userError "missing leaf interface for ordered hydration")
    let leafPath = work </> "ModuleProductB.exact.hi"
    liftIO $ writeBinIface (targetProfile (hsc_dflags producer)) QuietBinIFace NormalCompression leafPath leafIface
    leafHash <- liftIO $ SHA256.hash <$> BS.readFile leafPath
    let leafArtifact = artifact
          { exactModule = "ModuleProductB", exactPath = leafPath
          , exactSha256 = hex (BS.unpack leafHash)
          , exactRequirements = [(exactUnit artifact, exactModule artifact)] }
    ordered <- liftIO $ readExactIfaceArtifacts fresh [leafArtifact, artifact]
    interfaces <- case ordered of
      Right values | map (exactModule . fst) values == ["ModuleProductB", "ModuleProductA"] -> pure values
      Left reason -> liftIO $ ioError (userError reason)
      _ -> liftIO $ ioError (userError "exact interface indexing reordered original inputs")
    corruptMember <- liftIO $ readExactIfaceArtifacts fresh
      [leafArtifact, artifact { exactPath = tamperedHi }]
    unless (case corruptMember of Left _ -> True; Right _ -> False) $
      liftIO $ ioError (userError "corrupt member of an exact graph was admitted")
    unless (all (\owner -> case lookupHpt (hsc_HPT fresh) (mkModuleName owner) of
        Nothing -> True; Just _ -> False) ["ModuleProductA", "ModuleProductB"]) $
      liftIO $ ioError (userError "failed exact graph partially installed its interfaces")
    let restored = snd loaded
    unless (case mi_extra_decls restored of Nothing -> True; _ -> False) $
      liftIO $ ioError (userError "serialized home product retained defining Core")
    hydrated <- liftIO $ hydrateExactScope fresh interfaces
    let sourceGraph = mkModuleGraph
          [node | node@(ModuleNode _ summary) <- mgModSummaries' (hsc_mod_graph producer)
                , moduleNameString (moduleName (ms_mod summary)) == "ModuleProductB"]
    let duplicateLexical = projectExactLexicalGraph sourceGraph [(artifact, []), (otherUnit, [])]
          noCheckedValueImports noGeneratedScaffoldImports hydrated
    unless (case duplicateLexical of Left "duplicate virtual lexical owner" -> True; _ -> False) $
      liftIO $ ioError (userError "virtual lexical module names were not unique across units")
    let hidden = projectExactLexicalGraph sourceGraph [] noCheckedValueImports noGeneratedScaffoldImports hydrated
    unless (case hidden of Left _ -> True; Right _ -> False) $
      liftIO $ ioError (userError "implementation-only module became lexically importable")
    let lexicalResult = projectExactLexicalGraph sourceGraph [(artifact, [])]
          noCheckedValueImports noGeneratedScaffoldImports hydrated
    lexical <- case lexicalResult of
      Right (env,rows) -> do
        -- Independent GHC oracle for the authenticated serialized product.
        -- Production lexical installation is exercised by the World tests.
        liftIO $ forM_ rows $ \(selected,_) ->
          addHomeModuleToFinder (hsc_FC env) (hsc_home_unit env)
            (GWIB (mkModuleName (exactModule selected)) NotBoot)
            (ms_location (exactInterfaceSummary env selected))
        pure env
      Left reason -> liftIO $ ioError (userError reason)
    setSession lexical
    summary <- case consumerSummaries of
      [value] -> pure value
      _ -> liftIO $ ioError (userError "source-less consumer summary absent")
    parsed <- parseModule summary
    _ <- typecheckModule parsed
    pure ()

-- Shadow the scheduler before any catalogue product exists. The complete
-- roster fixes identities and ordinals. Only a reached group forces its
-- references, including the dependencies of every recursive peer.
type CatalogueGroup = (String, String, Word)

catalogueKey :: Module -> Word32 -> CatalogueGroup
catalogueKey owner ordinal = (unitString (moduleUnit owner),
  moduleNameString (moduleName owner),fromIntegral ordinal)

projectCatalogueDemand :: [PreparedModule] -> ProjectionContext
  -> (PreparedModule -> Set.Set Word32 -> Either ProjectionError [ProjectedGroup])
  -> Either ProjectionError (Map.Map CatalogueGroup ProjectedGroup)
projectCatalogueDemand modules context projectHome = do
  case Set.toList (Set.fromList [key | root <- seeds [], Just (key,_) <- [resolve root]]) of
    [] -> Left (MissingPreparedEntry (projectionEntry context))
    [_] -> pure ()
    _ -> Left (InvalidPreparedIdentity "ambiguous catalogue entry")
  let selected = close Set.empty (seeds (projectionAuxiliaryRoots context))
  projected <- mapM (lower selected) modules
  let rows = Map.fromList (concat projected)
  unless (sum (map length projected) == Map.size rows && Map.keysSet rows == selected) $
    Left (InvalidPreparedRepresentation "projection changed demanded HOME ordinals")
  pure rows
  where
    index = prepareHomeIndex modules
    seeds auxiliaries = nonDetEltsUniqSet (indexedPreparedSeedUniques
      (context { projectionAuxiliaryRoots = auxiliaries }) index)
    terminal binder = Map.member (idName binder) (projectionCurrentOriginals context)
      || Map.member (preparedRootIdentity binder) (projectionRetainedGenerations context)
    owners = Map.fromList
      [(getKey (varUnique binder), (catalogueKey (pmModule prepared) ordinal, edges))
      | prepared <- modules, (ordinal, group) <- preparedBindingGroups prepared
      , (binding,_) <- pmBindings group, let peers = topBinders binding
      , not (all terminal peers)
      , let edges = concatMap snd (preparedModuleReachFacts context group)
      , binder <- peers]
    resolve unique = Map.lookup (getKey unique) owners
    close seen [] = seen
    close seen (unique:rest) = case resolve unique of
      Just (key,edges) | Set.notMember key seen -> close (Set.insert key seen) (edges ++ rest)
      _ -> close seen rest
    lower selected prepared = do
      let ordinals = Set.fromList [ordinal | (ordinal,_) <- preparedBindingGroups prepared
            , Set.member (catalogueKey (pmModule prepared) ordinal) selected]
      if Set.null ordinals then pure [] else do
        groups <- projectHome prepared ordinals
        executable <- projectPreparedModuleGroupsSelected context prepared (Just ordinals)
        unless (groups == executable) $
          Left (InvalidPreparedRepresentation "fresh catalogue differs between Original and executable projection")
        pure [(catalogueKey (pmModule prepared) (projectedOriginalOrdinal group),group) | group <- groups]

-- Recompute from emitted globals independently of prepared STG references
-- and the inventory resolver. All binders of a recursive group share a row.
catalogueClosure :: Map.Map CatalogueGroup ProjectedGroup -> [Schema.SymbolIdentity]
  -> Map.Map CatalogueGroup ProjectedGroup
catalogueClosure rows = close Map.empty
  where
    suppliers = Map.fromList [(binder,(key,group)) | (key,group) <- Map.toList rows
      , binder <- projectedBinders group]
    close seen [] = seen
    close seen (identity:rest) = case Map.lookup identity suppliers of
      Just (key,group) | Map.notMember key seen ->
        let children = [Schema.globalIdentity global | global <- projectedGlobals (projectedBody group)
              , Schema.globalRequiredGeneration global == Nothing]
        in close (Map.insert key group seen) (children ++ rest)
      _ -> close seen rest

prepareCatalogueUnit :: PreparedPipelineResult -> PreparedModule -> IO (Schema.SymbolIdentity -> IO PreparedModule)
prepareCatalogueUnit result complete = do
  let owner = pmModule complete
      env = prHscEnv (pprPipelineResult result)
  original <- maybe (fail "missing HOME catalogue original") pure
    (Map.lookup (moduleName owner) (pprFinalizedModules result))
  location <- case [ms_location summary | ModuleNode _ summary <- mgModSummaries' (hsc_mod_graph env)
      , ms_mod summary == owner] of
    [found] -> pure found
    _ -> fail "missing HOME catalogue source location"
  sites <- Prepared.resolvePreparedSiteEnvironment env
  let plan = Prepared.homePlan original
  pure $ \symbol -> do
    unit <- maybe (fail ("no HOME unit for " ++ show symbol)) pure (Prepared.homeUnitFor plan symbol)
    Prepared.acquireHomeUnit sites env location (pprFrozenSiblings result) unit
      >>= Prepared.runPreparedModuleTask

selectCatalogueUnits :: PreparedPipelineResult -> OriginalProjectionCache -> ProjectionContext
  -> Set.Set Schema.SymbolIdentity -> [PreparedModule] -> IO ([Bool],[IndexedOriginal])
selectCatalogueUnits result cache context roots units = do
  let begin prepared = beginSupportSelection (pprNativeInputBasis result) cache
        (prHscEnv (pprPipelineResult result)) (pprProductInterfaces result) context prepared
        >>= maybe (fail "HOME component lost its original roster") pure
      close requested current =
        let (next,edges) = unzip (map (extendSupportSelection requested) current)
            pending = Set.unions edges
        in if Set.null pending then next else close pending next
  selections <- traverse begin units
  let symbols = Set.fromList (Map.elems (preparedTopIdentityBindings units))
  unless (Set.unions (map supportSymbols selections) == symbols && Set.isSubsetOf roots symbols) $
    fail "HOME component lost a routing name"
  unzip <$> traverse finishSupportSelection (close roots selections)

-- A failed group remains evidence at its own coordinate. Its dependent
-- disappears, while the independent constructor worker survives settlement.
verifyComponentOmissions :: PreparedPipelineResult -> PreparedModule -> ProjectionContext
  -> PreparedModuleProducts -> IO ()
verifyComponentOmissions result complete context products = do
  prepare <- prepareCatalogueUnit result complete
  cache <- Products.newOriginalProjectionCollector
  let worker = (projectionEntry context) { Schema.symbolOccurrence = "SafeTag" }
      env = prHscEnv (pprPipelineResult result)
      eager = [group | (owner,Right gs) <- preparedModuleProductOutcomes products
        , owner == pmModule complete, group <- gs]
      available = Set.fromList (concatMap projectedBinders eager)
      rejected = [row | (owner,rows) <- preparedModuleProductOmissions products
        , owner == pmModule complete, row <- rows]
  -- GHC can float the rejected operation into its own helper. Ask for
  -- the actual failed edge instead of guessing a generated spelling.
  (raw,dependent) <- case [(a,b) | OriginalGroupOmission _ [a] (ProjectionFailed RejectedTypedSite{}) <- rejected
      , OriginalGroupOmission _ [b] (DependsOnUnavailable [c]) <- rejected, a == c] of
    [pair] -> pure pair
    _ -> fail "missing eager typed-site rejection and immediate dependent"
  failedUnit <- prepare raw
  dependentUnit <- prepare dependent
  workerUnit <- prepare worker
  let units = [failedUnit,dependentUnit,workerUnit]
  -- Delay the very same constructor. Its declaring interface requires
  -- an evaluated entry, even before settlement with the other components.
  case Prepared.preparedBindingsWithOrdinals workerUnit of
    [(ordinal,(Stg.StgTopLifted (Stg.StgNonRec binder (Stg.StgRhsCon ccs con number _ [] ty)),uses))] -> do
      let thunk = Stg.StgRhsClosure emptyDVarSet ccs Stg.Updatable [] (Stg.StgConApp con number [] []) ty
          wrong = workerUnit { preparedBindings = [(Stg.StgTopLifted (Stg.StgNonRec binder thunk),uses)] }
      case projectSelectedOriginalHomeGroups (pprNativeInputBasis result) env (pprProductInterfaces result)
          context wrong (Set.singleton ordinal) of
        Left (RecoveredEntryContractMismatch name _ True _ False) | name == worker -> pure ()
        Left failure -> fail ("unexpected worker entry refusal " ++ show failure)
        Right _ -> fail "an original HOME component published a thunk as an evaluated constructor"
    _ -> fail "worker unit lost its nullary constructor"
  forM_ [units, reverse units] $ \ordered -> do
    (_,rows) <- selectCatalogueUnits result cache context (Set.fromList [dependent,worker]) ordered
    selected <- either (fail . show) pure (assembleOriginalProducts rows)
    let (settled,missing) = settleOriginalHomeModuleProducts env available selected
        omissions = preparedModuleProductOmissions settled
        outcomes = preparedModuleProductOutcomes settled
    constructors <- either (fail . show) pure (preparedModuleProductConstructors settled)
    case (map snd outcomes,map snd omissions) of
      ([Right [kept]],[[OriginalGroupOmission failed [a] (ProjectionFailed RejectedTypedSite{}),
                        OriginalGroupOmission blocked [b] (DependsOnUnavailable [c])]])
        | Set.null missing && a == raw && b == dependent && c == raw && failed /= blocked
        , projectedBinders kept == [worker] && not (null constructors)
        , [projectedBody kept] == [projectedBody group | group <- eager, projectedBinders group == [worker]] ->
            pure ()
      actual -> fail ("component omission or worker evidence changed " ++ show (missing,actual))

-- Use the eager catalogue as an independent oracle. The same-owner edge
-- crosses a preparation boundary only in the selected case. The coordinates
-- can differ from the eager roster, but the wire bodies must be identical.
verifyComponentProducts :: PreparedPipelineResult -> PreparedModule -> ProjectionContext
  -> Schema.SymbolIdentity -> Schema.SymbolIdentity -> [ProjectedGroup] -> IO ()
verifyComponentProducts result complete context via external eager = do
  prepare <- prepareCatalogueUnit result complete
  cache <- Products.newOriginalProjectionCollector
  let owner = pmModule complete
      env = prHscEnv (pprPipelineResult result)
      interfaces = pprProductInterfaces result
      basis = pprNativeInputBasis result
      root = projectionEntry context
      settleUnits selection available units = do
        (hits,rows) <- selectCatalogueUnits result cache selection (Set.singleton root) units
        products <- either (fail . show) pure (assembleOriginalProducts rows)
        let (index,reused) = assembleOriginalHomeIndex rows
            keys = Set.fromList . map getKey . nonDetEltsUniqSet
            (settled,missing) = settleOriginalHomeModuleProducts env available products
        unless (reused == length units && indexedHomeNames index == preparedTopIdentityBindings units
            && keys (indexedPreparedSeedUniques selection index) == keys (preparedSeedUniques selection units)) $
          fail "component HOME index differs from a full scan"
        case preparedModuleProductOutcomes settled of
          [(issued,Right groups)] | issued == owner && Set.null missing -> pure (hits,rows,groups)
          failed -> fail ("HOME component settlement failed " ++ show (missing, map snd failed))
      bodies groups = Map.fromList [(projectedBinders group,projectedBody group) | group <- groups]
  caller <- prepare root
  callee <- prepare via
  (cold,rows,groups) <- settleUnits context (Set.singleton external) [caller,callee]
  unless (all not cold && bodies groups == bodies eager && length groups == length eager) $
    fail ("selected component bodies differ from eager projection " ++ show (cold,groups,eager))
  -- A component cannot issue a complete module, even after reaching all of
  -- its groups. A refused whole request must preserve earlier group hits.
  (_,denied) <- projectCachedOriginalWithTops basis cache env interfaces context caller
  cached <- lookupCachedOriginalWithTops basis cache env interfaces context caller
  filtered <- beginSupportSelection basis cache env interfaces context (filterPreparedBindings (const True) caller)
  case preparedModuleProductOutcomes (fst (settleOriginalHomeModuleProducts env mempty [indexedOriginalRaw denied])) of
    [(_,Left (InvalidPreparedRepresentation _))] | isNothing cached && isNothing filtered -> pure ()
    _ -> fail "component or binding view was promoted to an original roster"
  (_,whole) <- projectCachedOriginalWithTops basis cache env interfaces context complete
  forM_ [rows ++ rows, whole : rows] $ \overlap -> case assembleOriginalProducts overlap of
    Left (InvalidPreparedRepresentation _) -> pure ()
    _ -> fail "duplicate or mixed-coverage HOME components were admitted"
  -- Replaying the same Core in reverse order creates new physical bodies
  -- with the original coordinates. It cannot replace the first cache entry.
  fresh <- traverse prepare [via,root]
  (rebuilt,_,replayed) <- settleUnits context (Set.singleton external) fresh
  unless (all not rebuilt && replayed == groups) $
    fail "replayed HOME components changed coordinates or shared unverified projections"
  (warm,_,reversed) <- settleUnits context (Set.singleton external) [callee,caller]
  unless (and warm && reversed == groups) $
    fail "warm reverse demand altered group evidence or renumbered ordinals"
  let retained = context { projectionRetainedGenerations = Map.singleton via 7 }
  (reused,_,isolated) <- settleUnits retained mempty [caller]
  unless (reused == [False] && [Schema.globalRequiredGeneration global | group <- isolated
      , global <- projectedGlobals (projectedBody group), Schema.globalIdentity global == via] == [Just 7]) $
    fail "a new same-owner generation reused stale evidence or expanded its callee"

verifyOriginalProductCatalogue :: FilePath -> IO ()
verifyOriginalProductCatalogue work = do
  let directory = work </> "original-product-catalogue"
      a = directory </> "ModuleProductCatalogA.hs"
      b = directory </> "ModuleProductCatalogB.hs"
      replyInternal = directory </> "Tidepool" </> "Agent" </> "Reply" </> "Internal.hs"
  createDirectoryIfMissing True directory
  copyFile "test-prepared-stg/ModuleProductCatalogA.hs" a
  copyFile "test-prepared-stg/ModuleProductCatalogB.hs" b
  createDirectoryIfMissing True (takeDirectory replyInternal)
  copyFile "test-prepared-stg/ReplyInternalFixture.hs" replyInternal
  result <- runPipelineSelected (PreparedProducts Nothing) b [directory]
  moduleA <- case [prepared | prepared <- pprModules result
      , moduleNameString (moduleName (pmModule prepared)) == "ModuleProductCatalogA"] of
    [prepared] -> pure prepared
    _ -> ioError (userError "catalogue pipeline omitted its defining module")
  moduleB <- case [prepared | prepared <- pprModules result
      , moduleNameString (moduleName (pmModule prepared)) == "ModuleProductCatalogB"] of
    [prepared] -> pure prepared
    _ -> ioError (userError "catalogue pipeline omitted its target module")
  let context = ProjectionContext
        { projectionProfile = "ghc-9.12-prepared-stg"
        , projectionToolchain = "ghc-9.12.2"
        , projectionTarget = Schema.TargetDescriptor Schema.X86_64
            Schema.LittleEndian 64 64 "sysv64" []
        , projectionRetainedGenerations = mempty
        , projectionCurrentOriginals = mempty
        , projectionEntry = Schema.SymbolIdentity "main" "ModuleProductCatalogB"
            "value" "consumeSafe" Nothing
        , projectionAuxiliaryRoots = []
        , projectionFormattingAuthority = Nothing
        , projectionTimeAuthority = Nothing
        , projectionJsonAuthority = Nothing
        , projectionTextUnit = Nothing
        }
      contextFor modul occurrence = context
        { projectionEntry = Schema.SymbolIdentity
            (T.pack (unitString (moduleUnit (pmModule moduleA))))
            modul "value" occurrence Nothing
        }
      selectedProgram modules modul occurrence = do
        (program, _) <- prepareProjection (contextFor modul occurrence) modules
          >>= projectSelected
        pure program
      eager selection = projectOriginalHomeModuleProducts (pprNativeInputBasis result)
        (prHscEnv (pprPipelineResult result)) (pprProductInterfaces result) selection mempty (pprModules result)
      products = eager context
      productA = case [groups | (owner, Right groups) <- preparedModuleProductOutcomes products
          , moduleNameString (moduleName owner) == "ModuleProductCatalogA"] of
        [groups] -> groups
        _ -> []
      assertRejected label modul occurrence =
        case selectedProgram (pprModules result) modul occurrence of
          Left (RejectedTypedSite _) -> pure ()
          other -> ioError (userError (label ++ " was not rejected: " ++ show other))
  let targetContext = contextFor "ModuleProductCatalogB" "consumeSafe"
      projectHome = projectSelectedOriginalHomeGroups (pprNativeInputBasis result)
        (prHscEnv (pprPipelineResult result)) (pprProductInterfaces result)
      predict selection = projectCatalogueDemand (pprModules result) (selection
        { projectionCurrentOriginals = Inventory.basisOriginalBindings (pprNativeInputBasis result) })
        (\prepared ordinals -> map projectedGroupWire <$> projectHome selection prepared ordinals)
      helper = contextFor "ModuleProductCatalogA" "safeValue"
      sibling = contextFor "ModuleProductCatalogB" "independentValue"
      absent = contextFor "ModuleProductCatalogB" "missingEntry"
      rejected = contextFor "ModuleProductCatalogB" "consumeDependentProgress"
  predicted <- either (fail . show) pure (predict targetContext)
  external <- either (fail . show) pure (predict helper)
  -- Neither a singleton with a shifted ordinal nor a view which happens to
  -- retain every binder may issue its own original coordinates.
  shifted <- case [group | (ordinal,group) <- preparedBindingGroups moduleA, ordinal /= 0
      , Map.member (catalogueKey (pmModule moduleA) ordinal) external] of
    group : _ -> pure group
    [] -> fail "catalogue fixture lacks a demanded nonzero ordinal"
  forM_ [shifted, filterPreparedBindings (const True) moduleA] $ \view ->
    case projectHome helper view (Set.singleton 0) of
      Left failure@(InvalidPreparedRepresentation _) -> do
        refusal <- try (requirePreviewProjection (Left failure)) :: IO (Either IOError ())
        either (const (pure ())) (const (fail "preview accepted a filtered original roster")) refusal
      _ -> fail "a filtered view issued an original HOME coordinate"
  separate <- either (fail . show) pure (predict sibling)
  let withSibling = targetContext { projectionAuxiliaryRoots = [projectionEntry sibling] }
      joint = targetContext { projectionAuxiliaryRoots = [projectionEntry sibling, projectionEntry helper] }
  extended <- either (fail . show) pure (predict withSibling)
  together <- either (fail . show) pure (predict joint)
  let combined = Map.union predicted separate
      changed left right = Map.keys (Map.differenceWith
        (\actual expected -> if actual == expected then Nothing else Just actual) left right)
  unless (Map.size separate == 1 && Map.disjoint separate predicted
      && Map.keysSet together == Map.keysSet combined) $
    fail ("an independent auxiliary changed the entry closure or its original coordinates "
      ++ show (Map.keys predicted, Map.keys separate, changed together combined, changed combined together,
        map (map Schema.symbolOccurrence . projectedBinders) (Map.elems separate)))
  unless (predict absent == Left (MissingPreparedEntry (projectionEntry absent))
      && predict (targetContext { projectionAuxiliaryRoots = [projectionEntry absent] }) == Right predicted) $
    fail "catalogue discovery confused a missing entry with an absent auxiliary"
  case predict (targetContext { projectionAuxiliaryRoots = [projectionEntry rejected] }) of
    Left (RejectedTypedSite _) -> pure ()
    _ -> fail "catalogue discovery missed an unsupported auxiliary dependency"
  originalInterfaces <- newOriginalInterfaceArtifacts (prHscEnv (pprPipelineResult result))
    (pprFinalizedModules result) [] directory
  -- Mix a cached defining owner with a fresh target in the same admission.
  collector <- Products.newOriginalProjectionCollector
  let env = prHscEnv (pprPipelineResult result)
      indexed prepared = projectCachedOriginalWithTops (pprNativeInputBasis result)
        collector env (pprProductInterfaces result) context prepared
  (cold,_) <- indexed moduleA
  (originalModules, originalContext) <-
    (withCompilerExecutor (const (pure ())) serialCompilerExecutionGrant >=> finishCompletion) $ \executor ->
      Products.prepareOriginalProductsWithCollector (pprNativeInputBasis result) collector executor
        env Nothing (pprProductInterfaces result) context Set.empty (pprModules result)
  warm <- mapM indexed [moduleA,moduleB]
  unless (not cold && all fst warm) $
    fail "catalogue did not retain both the primed and newly projected owners"
  -- Even rejected owners need the complete definition census. The assigned
  -- namespace and the unique map must both be disjoint for composition.
  let checkAssignment expected modules = do
        rows <- mapM (fmap snd . indexed) modules
        let (assembled,count) = assembleOriginalHomeIndex rows
        unless (count == expected && indexedHomeNames assembled == preparedTopIdentityBindings modules) $
          fail ("HOME identity assignment disagrees with ordered construction " ++ show (count,expected))
  checkAssignment 2 [moduleA,moduleB]
  checkAssignment 0 [moduleA,filterPreparedBindings (const False) moduleA]
  checkAssignment 0 [moduleA,moduleB {preparedBindings=pmBindings moduleA}]
  admitted <- Products.admitCurrentOriginalProducts originalInterfaces directory result originalContext
  inventory <- maybe (ioError (userError "catalogue did not issue its current original inventory")) pure
    (Products.preparedCurrentOriginalInventory admitted)
  targetScope <- either (ioError . userError . show) pure (Inventory.targetProjectionScope
    (Products.currentNativeInventory inventory) (Inventory.ExecutableOutputRoots (projectionEntry targetContext) [] []))
  let currentContext = targetContext { projectionCurrentOriginals = Inventory.targetOriginalBindings targetScope }
  current <- either (ioError . userError . show) (pure . fst)
    (prepareProjection currentContext originalModules >>= projectSelected)
  let defined = Set.fromList
        [identity | group <- Schema.programBindings current
          , Schema.TopBinding identity _ <- case group of
              Schema.NonRecursive binding -> [binding]
              Schema.Recursive bindings -> bindings]
      currentSafe = [Schema.globalIdentity global | global <- Schema.programGlobals current
        , Schema.symbolModule (Schema.globalIdentity global) == "ModuleProductCatalogA"
        , Schema.symbolOccurrence (Schema.globalIdentity global) == "safeValue"]
  unless (not (Map.null (projectionCurrentOriginals currentContext))
      && projectionEntry currentContext `Set.member` defined
      && length currentSafe == 1 && all (`Set.notMember` defined) currentSafe) $
    ioError (userError "target projection did not reference its compiler-admitted current original")
  assertRejected "direct raw progress helper" "ModuleProductCatalogA" "rawProgress"
  assertRejected "helper depending on raw progress" "ModuleProductCatalogA" "dependentProgress"
  assertRejected "transitive target depending on raw progress"
    "ModuleProductCatalogB" "consumeDependentProgress"
  case productA of
    groups@(_ : _) -> do
      let groupNames = map (map Schema.symbolOccurrence . projectedBinders) groups
          safePresent = any (elem "safeValue") groupNames
          invalidPresent = any (any (`elem` ["rawProgress", "dependentProgress"])) groupNames
          sourceGroups = Set.fromList
            [ (fromIntegral index :: Word32,
                Set.fromList (map (T.pack . occNameString . nameOccName . idName)
                  (topBinders binding)))
            | (index, (binding, _)) <- zip [0 :: Int ..] (pmBindings moduleA) ]
          retainedGroups =
            [ (projectedOriginalOrdinal group, Set.fromList (map Schema.symbolOccurrence
                (projectedBinders group))) | group <- groups ]
          -- GHC may replace the source names with worker names. Multiple
          -- binders in one original group still prove the recursive pair.
          hasRecursiveGroup = any ((> 1) . length . projectedBinders) groups
      unless (safePresent && not invalidPresent && hasRecursiveGroup
          && all (`Set.member` sourceGroups) retainedGroups) $
        ioError (userError ("fresh catalogue has missing/invalid group evidence: "
          ++ show (safePresent, invalidPresent, hasRecursiveGroup, retainedGroups)))
      unless (length groups < length (pmBindings moduleA)) $
        ioError (userError "fresh catalogue did not omit rejected and dependent groups")
    _ -> ioError (userError "fresh catalogue omitted eligible defining module")
  let native = Products.currentNativeInventory inventory
      packageDemand retained identities = Inventory.requiredAdmittedOriginalPackageDemand native retained
        (map Inventory.ExternalOriginalReference identities)
      coordinate owner = catalogueKey owner . projectedOriginalOrdinal
  (safe,expectedGroup) <- case [(identity,coordinate (pmModule moduleA) group)
      | identity <- currentSafe, group <- productA, identity `elem` projectedBinders group] of
    [found] -> pure found
    _ -> fail "safe imported global lost its defining original group"
  accepted <- either (fail . show) pure (packageDemand Set.empty [safe])
  unless (expectedGroup `Set.member` Inventory.originalExternalHomeGroups accepted) $
    fail "target's imported global did not select the admitted safe group"

  -- A private target and its helper close locally. The one reference to
  -- the support module must still reach the exact same recursive closure.
  (_,supportContext) <- (withCompilerExecutor (const (pure ())) serialCompilerExecutionGrant >=> finishCompletion) $ \executor ->
    Products.prepareOriginalProductsWithCollector (pprNativeInputBasis result) collector executor
      env Nothing (pprProductInterfaces result) context Set.empty [moduleA]
  supportOnly <- Products.admitCurrentOriginalProducts originalInterfaces directory result supportContext
  supportInventory <- maybe (fail "missing support inventory") pure (Products.preparedCurrentOriginalInventory supportOnly)
  let driver = contextFor "ModuleProductCatalogB" "consumeViaHelper"
      privateRoots = Inventory.PrivateExecutableOutputRoots (projectionEntry driver) [projectionEntry sibling] []
      issued = Products.currentNativeInventory supportInventory
  case Inventory.targetProjectionScope native privateRoots of
    Left (Inventory.NativeInventoryBinderConflict _) -> pure ()
    _ -> fail "private driver was also admitted as a native owner"
  extendedIndex <- either (fail . show) pure (extendPrivateHomeIndex moduleB (Products.currentOriginalHomeIndex supportInventory))
  case extendPrivateHomeIndex moduleB extendedIndex of
    Left (Inventory.NativeInventoryBackingFailure _) -> pure ()
    _ -> fail "private index admitted the driver twice"
  privateScope <- either (fail . show) pure (Inventory.targetProjectionScope issued privateRoots)
  missingScope <- either (fail . show) pure (Inventory.targetProjectionScope issued
    (Inventory.PrivateExecutableOutputRoots (projectionEntry driver) [projectionEntry absent] []))
  missing <- try (prepareTargetHomeSelection False missingScope driver extendedIndex)
  case missing of
    Left (Inventory.TargetRootWithoutCurrentGroup identity) | identity == projectionEntry absent -> pure ()
    _ -> fail "private scope silently lost a required entry"
  privateSelection <- prepareTargetHomeSelection False privateScope driver extendedIndex
  let (_,_,initialReach,_) = homeRecoveryBasis privateSelection
      reached = admitReachFacts (nonDetEltsUniqSet (indexedPreparedSeedUniques driver extendedIndex)) [] initialReach
  cache <- newPreparedBodyCache
  private <- projectPreparedPackageProjection cache env [] "consumeViaHelper" privateSelection [] [] reached Nothing
    >>= either (fail . show) pure
  let privateSeeds = packageProjectionDemandSeeds private
  privateDemand <- either (fail . show) pure
    (Inventory.requiredAdmittedOriginalPackageDemand issued Set.empty privateSeeds)
  unless (null [identity | Inventory.CurrentOriginalDefinition identity <- privateSeeds]
      && [Schema.globalIdentity global | global <- packageProjectionGlobals private
           , Schema.symbolModule (Schema.globalIdentity global) == "ModuleProductCatalogA"] == [safe]
      && Inventory.originalExternalHomeGroups privateDemand == Inventory.originalExternalHomeGroups accepted) $
    fail "private helper escaped the target or failed to import its support closure"

  -- The entry is a local demand even though it never appears in the global
  -- table. Retaining safeValue changes only its direct seed. The current
  -- entry's certified dependencies still follow their original owners.
  let index = Products.currentOriginalHomeIndex inventory
      entry = projectionEntry currentContext
      uniqueKeys = Set.fromList . map getKey . nonDetEltsUniqSet
  unless (indexedHomeNames index == preparedTopIdentityBindings originalModules) $
    fail "admitted HOME bindings differ from the complete original roster"
  forM_ [targetContext,helper,joint,absent,rejected] $ \selection -> do
    let actual = uniqueKeys (indexedPreparedSeedUniques selection index)
        expected = uniqueKeys (preparedSeedUniques selection originalModules)
    unless (actual == expected && Set.null expected == (selection == absent)) $
      fail ("admitted HOME seeds differ from full scan "
        ++ show (projectionEntry selection,projectionAuxiliaryRoots selection,actual,expected))
  entryGroup <- case [coordinate owner group
      | (owner, Right groups) <- preparedModuleProductOutcomes products, owner == pmModule moduleB
      , group <- groups, entry `elem` projectedBinders group] of
    [found] -> pure found
    _ -> fail "target lost its defining original group"
  let eagerRows output = Map.fromList
        [(coordinate owner group,group) | (owner, Right groups) <- preparedModuleProductOutcomes output
        , group <- groups]
      baseline = catalogueClosure (eagerRows products)
      expectedRows = baseline [entry]
      expectedGroups = Map.keysSet expectedRows
      jointRows = catalogueClosure (eagerRows (eager joint)) (entry : projectionAuxiliaryRoots joint)
      retainedContext = targetContext { projectionRetainedGenerations = Map.singleton safe 7 }
      retainedEntry = catalogueClosure (eagerRows (eager retainedContext)) [entry]
  retainedRows <- either (fail . show) pure (predict retainedContext)
  unless (Map.keys retainedRows == [entryGroup] && retainedRows == retainedEntry
      && [Schema.globalRequiredGeneration global | group <- Map.elems retainedRows
          , global <- projectedGlobals (projectedBody group), Schema.globalIdentity global == safe] == [Just 7]) $
    fail ("catalogue traversed a retained reference or lost its generation "
      ++ show (Map.keys retainedRows, Map.keys retainedEntry))
  -- The same physical roster can serve both contexts. Its old eligibility
  -- and lowered globals cannot decide a new retained-generation request.
  support <- Products.newOriginalProjectionCollector
  let checkSupport cache selection expectedHit expected = do
        plan <- beginSupportSelection (pprNativeInputBasis result) cache env
          (pprProductInterfaces result) selection moduleB
          >>= maybe (fail "catalogue lost eligible support module") pure
        let (reached,_) = extendSupportSelection (Set.singleton entry) plan
        (hit,row) <- finishSupportSelection reached
        let (settled,_) = settleOriginalHomeModuleProducts env (Set.singleton safe) [indexedOriginalRaw row]
        case preparedModuleProductOutcomes settled of
          [(owner,Right [group])] | owner == pmModule moduleB, hit == expectedHit
            , Just group == Map.lookup entryGroup expected -> pure ()
          _ -> fail ("indexed support disagrees with eager projection, observed hit " ++ show hit)
  checkSupport support targetContext False expectedRows
  checkSupport support targetContext True expectedRows
  checkSupport support retainedContext False retainedRows
  checkSupport support retainedContext True retainedRows
  checkSupport collector targetContext True expectedRows
  -- An executable can reach an unavailable import directly or through an
  -- local helper. A different entry in the same cached support module
  -- must still run. Compare actual projected bodies with the independent
  -- traversal of the full emitted catalogue, including original ordinals.
  coldSupport <- Products.newOriginalProjectionCollector
  let selectSupport cache root = do
        plan <- beginSupportSelection (pprNativeInputBasis result) cache env
          (pprProductInterfaces result) targetContext moduleB
          >>= maybe (fail "activation support lost its original roster") pure
        let close demanded current =
              let (next,imports) = extendSupportSelection demanded current
              in if Set.null imports then next else close imports next
        finishSupportSelection (close (Set.singleton root) plan)
      settle row available = settleOriginalHomeModuleProducts env available [indexedOriginalRaw row]
      expectedSupport root = Map.filterWithKey
        (\(_,name,_) _ -> name == moduleNameString (moduleName (pmModule moduleB)))
        (baseline [root])
      checkAvailable root (settled,missingImports) =
        unless (Set.null missingImports && eagerRows settled == expectedSupport root) $
          fail ("support selection leaked or lost a group " ++ show (root,missingImports,Map.keys (eagerRows settled)))
      executable root = do
        program <- either (fail . show) pure (selectedProgram [moduleB]
          (Schema.symbolModule root) (Schema.symbolOccurrence root))
        pure (\available -> Products.requireOriginalExecutableGlobals env available (Schema.programGlobals program))
      indirect = projectionEntry driver
      independent = projectionEntry sibling
  unless (Map.size (expectedSupport indirect) > Map.size (expectedSupport entry)
      && Map.member entryGroup (expectedSupport indirect)
      && Map.disjoint (expectedSupport independent) (expectedSupport indirect)) $
    fail "support fixture lost its transitive or independent entry"
  verifyComponentProducts result moduleB driver entry safe (Map.elems (expectedSupport indirect))
  verifyComponentOmissions result moduleA helper products
  forM_ [indirect,entry,independent] $ \root -> do
    checkExecutable <- executable root
    requirePreviewProjection (checkExecutable (Set.singleton safe))
    forM_ [coldSupport,collector] $ \cache -> do
      (_,row) <- selectSupport cache root
      checkAvailable root (settle row (Set.singleton safe))
      let unavailable@(withdrawn,missingImports) = settle row Set.empty
      case checkExecutable Set.empty of
        Right () | root == independent -> checkAvailable root unavailable
        Left failure@(UnavailableOriginalHomeDependencies [symbol])
          | root /= independent, symbol == safe, missingImports == Set.singleton safe
          , [(owner,Left reason)] <- preparedModuleProductOutcomes withdrawn
          , owner == pmModule moduleB, reason == failure -> do
              outcome <- try (requirePreviewProjection (checkExecutable Set.empty))
                :: IO (Either PreviewOriginalDependenciesUnavailable ())
              either (const (pure ())) (const (fail "missing executable dependency was accepted")) outcome
        _ -> fail ("support availability disagrees with the projected executable " ++ show (root,missingImports))
  -- Independent requests can grow the same physical allocation in either
  -- order. A hit must return just the current roots, even after merging.
  let branch root = do
        fork <- Products.newOriginalProjectionCollector
        (hit,row) <- selectSupport fork root
        when hit (fail "a private projection branch reported a cold hit")
        checkAvailable root (settle row (Set.singleton safe))
        freezeOriginalProjectionCache fork
  left <- branch indirect
  right <- branch independent
  bodies <- freezePreparedBodyCache cache
  forM_ [(left,right),(right,left)] $ \(old,new) -> do
    merged <- thawOriginalProjectionCache (mergeOriginalProjectionSnapshots bodies old new)
    forM_ [independent,entry,indirect] $ \root -> do
      (hit,row) <- selectSupport merged root
      unless hit (fail "a merged support projection lost reached groups")
      checkAvailable root (settle row (Set.singleton safe))
  -- A diagnostic token names one exact outcome set. Projecting fewer
  -- groups from a complete donor must not report that token for the subset.
  bracket (lookupEnv "TIDEPOOL_TIMING")
    (maybe (unsetEnv "TIDEPOOL_TIMING") (setEnv "TIDEPOOL_TIMING")) $ \_ -> do
      setEnv "TIDEPOOL_TIMING" "1"
      observed <- Products.newOriginalProjectionCollector
      (_,complete) <- projectCachedOriginalWithTops (pprNativeInputBasis result)
        observed env (pprProductInterfaces result) targetContext moduleB
      (hit,row) <- selectSupport observed entry
      checkAvailable entry (settle row (Set.singleton safe))
      unless (hit && isJust (rawProjectionObservation (indexedOriginalRaw complete))
          && isNothing (rawProjectionObservation (indexedOriginalRaw row))) $
        fail "selected groups claimed the diagnostic identity of a complete projection"
  -- Auxiliary roots carry their answer types. Equal coordinates alone do
  -- not authorize reuse across a change of role, even for a known helper.
  unless (together == jointRows && changed together combined == Set.toAscList
      (Set.insert expectedGroup (Map.keysSet separate))
      && all (\key -> projectedTypes (projectedBody (together Map.! key))
                   /= projectedTypes (projectedBody (combined Map.! key))) (changed together combined)) $
    fail ("auxiliary type evidence disagrees with the matched catalogue "
      ++ show (changed together jointRows, changed together combined))
  -- Keep the emitted inventory distinct from the rows reachable through
  -- its edges. Losing a reference can strand an otherwise valid group.
  let discrepancies rows =
        (expectedGroups `Set.difference` Map.keysSet (catalogueClosure rows [entry]),
         Map.keysSet rows `Set.difference` expectedGroups)
  unless (discrepancies predicted == (Set.empty,Set.empty) && predicted == expectedRows
      && external == baseline [safe] && Map.keysSet external == Inventory.originalExternalHomeGroups accepted
      && separate == baseline [projectionEntry sibling]) $
    fail ("pre-projection HOME demand disagrees with eager products "
      ++ show (discrepancies predicted,Map.keysSet external,
        Inventory.originalExternalHomeGroups accepted, changed predicted expectedRows))

  -- Adding the independent auxiliary must leave every earlier row intact.
  -- For the original entry alone the very same selection has one extra row.
  unless (discrepancies extended == (Set.empty,Map.keysSet separate)
      && Map.restrictKeys extended expectedGroups == predicted) $
    fail ("independent demand altered the entry closure " ++ show (discrepancies extended))

  (recursive,peers) <- case [(key,projectedBinders group) | (key,group) <- Map.toList (baseline [safe])
      , length (projectedBinders group) > 1] of
    [pair] -> pure pair
    _ -> fail "expected safeValue to reach one recursive group"
  -- Remove its incoming edge below the entry while keeping every group.
  -- Row counts and the entry's own imports are unchanged.
  let entersPair global = Schema.globalIdentity global `elem` peers
  (source,body) <- case [(key,projectedBody group) | (key,group) <- Map.toList predicted
      , key /= entryGroup, key /= recursive, global <- projectedGlobals (projectedBody group)
      , entersPair global] of
    [edge] -> pure edge
    _ -> fail "expected one transitive reference into the recursive group"
  let severed = Map.adjust (\group -> group { projectedBody = body
        { projectedGlobals = filter (not . entersPair) (projectedGlobals body) } }) source predicted
  unless (discrepancies severed == (Set.singleton recursive,Set.empty)) $
    fail ("lost transitive edge escaped detection " ++ show (discrepancies severed))
  -- The generic recovery graph still contains the rejected sibling. Cutting
  -- its body must preserve the complete census and the actual reached set.
  let projectScope selected expectedBodies = do
        scope <- either (fail . show) pure (Inventory.targetProjectionScope native
          (Inventory.ExecutableOutputRoots entry [] (projectionAuxiliaryRoots selected)))
        selection <- prepareTargetHomeSelection False scope selected index
        let reference = prepareHomeSelection
              (selected {projectionCurrentOriginals = Inventory.targetOriginalBindings scope}) index
            close view = let (_,_,base,_) = homeRecoveryBasis view
              in admitReachFacts (nonDetEltsUniqSet (indexedPreparedSeedUniques selected index)) [] base
            full = close reference
            reach = close selection
            bodies = sizeUFM . topDependencies
        unless (uniqueKeys (admittedTops reach) == uniqueKeys (admittedTops full)
            && uniqueKeys (reachedUniques reach) == uniqueKeys (reachedUniques full)
            && maybe (bodies reach == bodies full)
                 (\count -> bodies reach == count && count < bodies full) expectedBodies) $
          fail ("target HOME recovery lost its census, closure or body cut "
            ++ show (projectionAuxiliaryRoots selected,bodies reach,bodies full))
        cache <- newPreparedBodyCache
        projectPreparedPackageProjection cache env [] (Schema.symbolOccurrence entry) selection [] [] reach Nothing
      auxiliary root = targetContext {projectionAuxiliaryRoots = [projectionEntry root]}
  blocked <- projectScope (auxiliary rejected) Nothing
  case blocked of
    Left (RejectedTypedSite _) -> pure ()
    _ -> fail "target HOME recovery hid a rejected auxiliary"
  forM_ [(auxiliary absent,1),(withSibling,2)] $ \(selected,count) -> do
    answer <- projectScope selected (Just count)
    either (fail . show) (const (pure ())) answer
  forM_ [Nothing, Just 7] $ \generation -> do
    let generations = maybe Map.empty (Map.singleton safe) generation
        selected = targetContext { projectionRetainedGenerations = generations }
    projection <- projectScope selected (Just 1) >>= either (fail . show) pure
    let seeds = packageProjectionDemandSeeds projection
        safeGenerations = [Schema.globalRequiredGeneration global
          | global <- packageProjectionGlobals projection, Schema.globalIdentity global == safe]
    unless (safeGenerations == [generation]
        && [identity | Inventory.CurrentOriginalDefinition identity <- seeds] == [entry]
        && Inventory.ExternalOriginalReference entry `notElem` seeds
        && (Inventory.ExternalOriginalReference safe `elem` seeds) == (generation == Nothing)) $
      fail ("incorrect local or imported demand seeds " ++ show (generation, safeGenerations, seeds))
    demand <- either (fail . show) pure
      (Inventory.requiredAdmittedOriginalPackageDemand native (Map.keysSet generations) seeds)
    unless (Inventory.originalExternalHomeGroups demand == expectedGroups) $
      fail ("target demand differs from its defining group and imported closure "
        ++ show (generation, expectedGroups, Inventory.originalExternalHomeGroups demand))

  consumer <- either (fail . show) pure
    (selectedProgram [moduleB] "ModuleProductCatalogB" "consumeDependentProgress")
  omitted <- case [Schema.globalIdentity global | global <- Schema.programGlobals consumer
      , Schema.symbolModule (Schema.globalIdentity global) == "ModuleProductCatalogA"
      , Schema.globalIdentity global `notElem` concatMap projectedBinders productA
      , Schema.globalRequiredGeneration global == Nothing] of
    [found] -> pure found
    observed -> fail ("expected the consumer's omitted helper import, got " ++ show observed)
  unless (packageDemand Set.empty [omitted] == Left (Inventory.NativeInventoryMissingHomeBinding omitted)) $
    fail "absent original helper received a HOME package demand"
  retained <- either (fail . show) pure (packageDemand (Set.singleton omitted) [omitted])
  unless (Set.null (Inventory.originalExternalHomeGroups retained)
      && null (Inventory.originalExternalPackageGlobals retained)) $
    fail "retained helper crossed its generation boundary"
