module SiteComponentHistoryChecks (verifySiteComponentHistories) where

import Control.Monad (forM_, unless)
import Control.Monad.IO.Class (liftIO)
import Control.Concurrent (forkFinally, killThread)
import Control.Concurrent.MVar (MVar, newEmptyMVar, putMVar, readMVar)
import Control.Exception (AsyncException(ThreadKilled), bracket, fromException)
import Data.Either (isLeft)
import Data.IntMap.Strict qualified as IntMap
import Data.List (sortOn)
import Data.List.NonEmpty (NonEmpty(..))
import Data.Map.Strict qualified as Map
import Data.Maybe (isJust)
import Data.Set qualified as Set
import GHC
import GHC.Core (Bind(Rec), bindersOfBinds)
import GHC.Driver.Env (hsc_HPT)
import GHC.Driver.Main (hscSimplify, hscTidy)
import GHC.Driver.Session (gopt_set, gopt_unset, updOptLevel)
import GHC.Types.Name (isExternalName, nameModule_maybe, nameOccName, nameUnique)
import GHC.Types.Name.Occurrence (occNameString)
import GHC.Types.Unique (getKey)
import GHC.Types.Var (varName)
import GHC.Unit.Home.ModInfo (lookupHpt)
import GHC.Unit.Module.ModGuts (cg_binds)
import System.Directory (copyFile, createDirectoryIfMissing)
import System.Environment (lookupEnv, setEnv, unsetEnv)
import System.FilePath ((</>))
import System.Process (readProcess)
import System.Timeout (timeout)
import Tidepool.CompilerExecution (compilerExecutionGrant, withCompilerExecutor, runCompilerTasks)
import Tidepool.EffectSchema (ysSite, ysOrigin, ysOrdinal)
import Tidepool.ExecutionProjection qualified as Projection
import Tidepool.ExecutionSchema qualified as Wire
import Tidepool.FatIface
import Tidepool.FinalizedCore (captureFinalizedCore, decodeFinalizedCore)
import Tidepool.FinalizedModule (FinalizedModule, newFinalizedModule, finalizedHomeModInfo, finalizedTidyGuts)
import Tidepool.Identity (nameSymbolIdentity)
import Tidepool.PreparedStg
import Tidepool.RequestCompletion (finishCompletion)

assert :: Bool -> String -> IO ()
assert condition message = unless condition (fail message)

-- Real interfaces issue both the private components and their changing site
-- authority. Neither prepared units nor consumed witnesses are fabricated.
verifySiteComponentHistories :: FilePath -> IO ()
verifySiteComponentHistories directory = do
  let actor = directory </> "Tidepool/Actor.hs"
      scope = directory </> "Tidepool/Scope/Internal.hs"
      source = directory </> "SiteComponentUse.hs"
      fixture name target = copyFile ("test-prepared-stg/site-fixtures" </> name) target
  createDirectoryIfMissing True (directory </> "Tidepool/Internal")
  createDirectoryIfMissing True (directory </> "Tidepool/Scope")
  copyFile "lib/Tidepool/Internal/RequestSite.hs" (directory </> "Tidepool/Internal/RequestSite.hs")
  fixture "TypedPreparationActor.hs" actor
  fixture "SiteComponentScope.hs" scope
  fixture "SiteComponentFixture.hs" (directory </> "SiteComponentFixture.hs")
  fixture "SiteComponentUse.hs" source
  libdir <- takeWhile (/= '\n') <$> readProcess "ghc" ["--print-libdir"] ""
  runGhc (Just libdir) $ do
    flags <- getSessionDynFlags
    _ <- setSessionDynFlags
      ((`gopt_set` Opt_WriteInterface) $ (`gopt_set` Opt_WriteIfSimplifiedCore)
       $ (`gopt_set` Opt_ForceRecomp) $ (`gopt_unset` Opt_OmitInterfacePragmas)
       $ (`gopt_unset` Opt_IgnoreInterfacePragmas) $ updOptLevel 0 flags)
        { importPaths = directory : importPaths flags
        , hiDir = Just directory, objectDir = Just directory
        , backend = ncgBackend, ghcLink = NoLink }
    target <- guessTarget source Nothing Nothing
    setTargets [target]
    let reload = do
          loaded <- load LoadAllTargets
          case loaded of Failed -> fail "site component fixture did not compile"; Succeeded -> pure ()
          getSession
    environment <- reload
    info <- getModuleInfo =<< findModule (mkModuleName "SiteComponentFixture") Nothing
    names <- maybe (fail "site fixture has no module info") (pure . modInfoExports) info
    otherInfo <- getModuleInfo =<< findModule (mkModuleName "SiteComponentUse") Nothing
    otherNames <- maybe (fail "site usage has no exports") (pure . modInfoExports) otherInfo
    let root = exported names
        exported candidates occurrence = case filter ((== occurrence) . occNameString . nameOccName) candidates of
          [name] -> name
          _ -> error ("missing genuine site root " ++ occurrence)
        rootA = root "answerA"
        rootB = root "answerB"
    summary <- getModSummary (mkModuleName "SiteComponentFixture")
    sourceCore <- parseModule summary >>= typecheckModule >>= desugarModule
    home <- maybe (fail "loaded fixture has no defining HOME module") pure
      (lookupHpt (hsc_HPT environment) (ms_mod_name summary))
    original <- liftIO $ do
      (tidy, _) <- hscSimplify environment [] (coreModule sourceCore) >>= hscTidy environment
      newFinalizedModule environment home tidy
    (fat, owners, bodies, selectionA, selectionAB, first, grown) <- liftIO $ do
      fat <- newFatIfaceCache
      owners <- newOwnerInterfaceCache
      bodies <- newPreparedBodyCache
      let selectFrom cache (name :| rest) = lookupFatIfaceComponents environment cache
            (maybe (error "site root has no defining owner") id (nameModule_maybe name)) (name:rest) >>= \case
              FatIfaceComponents selected -> pure selected
              other -> fail ("genuine site component selection failed: " ++ describe other)
          select = selectFrom fat
      selectionA <- select (rootA :| [])
      selectionB <- select (rootB :| [])
      selectionAB <- select (rootA :| [rootB])
      assert (length (fatSelectionComponents selectionA) == 1
          && length (fatSelectionComponents selectionB) == 1
          && fatSelectionVersion selectionB == fatSelectionVersion selectionAB
          && length (fatSelectionComponents selectionAB) == 2)
        "site fixture did not produce two distinct true private components"
      acquire <- newPreparedComponentUnitsPreparer environment owners bodies
      firstTask <- acquire Nothing selectionA >>= requireRight
      first <- runPreparedComponentTask firstTask >>= requireRight
      grownTask <- acquire (Just first) selectionAB >>= requireRight
      assert (length (preparedComponentTaskPending grownTask) == 1)
        "A to A+B scheduled a completed component or its shared workers"
      pending <- case preparedComponentTaskPending grownTask of
        [unit] -> pure unit
        _ -> fail "site growth did not expose exactly its actual B task"
      completedB <- cancelAfterPreparation pending
      let known = preparedComponentTaskKnown grownTask
          completeWith unit = finishPreparedComponentTask grownTask
            (Map.insert (preparedUnitTaskKey pending) unit known)
      _ <- requireRight (completeWith completedB)
      assert (not (Map.null known) && all (isLeft . completeWith) (Map.elems known))
        "an already completed A or worker supplied the new B coordinate"
      retryTask <- acquire (Just first) selectionAB >>= requireRight
      grown <- runPreparedComponentTask retryTask >>= requireRight
      assert (maybe False (samePreparedUnit completedB)
          (Map.lookup (preparedUnitTaskKey pending) (preparedComponentUnitRows grown)))
        "cancelled incorporation lost the genuinely completed site body on retry"
      validatePreparedComponents grown
      assertPreserved "growth replaced A or its shared workers" first grown
      let modules = preparedComponentModules grown
          sites = concatMap pmYieldSites modules
          internalTops = Map.unions (map pmStableTopSpellings
            (filter preparedUsesSiteAuthority modules))
          originalNames = Set.fromList (map varName (fatComponentAllBinders
            (head (fatSelectionComponents selectionAB))))
      assert (length sites == 2 && Set.size (Set.fromList (map ysSite sites)) == 2
          && all (null . pmSiteRejections) modules)
        "separate component arenas lost or duplicated a genuine typed site"
      assert (not (Map.null (Map.withoutKeys internalTops originalNames)))
        ("site fixture did not exercise genuinely new emitted tops: " ++ show
          [(occNameString (nameOccName name), isExternalName name, Set.member name originalNames)
          | unit <- filter preparedUsesSiteAuthority modules
          , (binding,_) <- pmBindings unit, binder <- Projection.topBinders binding
          , let name = varName binder])
      let groups = IntMap.elems (IntMap.unions
            (map fatComponentBindings (fatSelectionComponents selectionAB)))
          owner = fatOriginalOwner (fatSelectionVersion selectionAB)
      assert (isJust (lookupHpt (hsc_HPT environment) (moduleName owner))
          && any (\case Rec{} -> True; _ -> False) groups)
        "site fixture lost its HOME original or private recursion"
      eagerOwners <- newOwnerInterfaceCache
      eagerBodies <- newPreparedBodyCache
      eager <- prepareRecoveredBodies environment eagerOwners eagerBodies owner groups >>= requireRight
      incremental <- requireRight (project modules)
      reference <- requireRight (project [eager])
      assert (length (Wire.programSites incremental) == 2
          && Wire.programTypes incremental == Wire.programTypes reference
          && sortOn Wire.siteId (Wire.programSites incremental) == sortOn Wire.siteId (Wire.programSites reference)
          && sortOn Wire.constructorIdentity (Wire.programConstructors incremental)
              == sortOn Wire.constructorIdentity (Wire.programConstructors reference))
        "component preparation changed eager HOME site evidence or constructor layouts"

      -- Independent caches keep reverse growth and joint preparation cold.
      let independent = do
            contexts <- newOwnerInterfaceCache
            cache <- newPreparedBodyCache
            newPreparedComponentUnitsPreparer environment contexts cache
          finish task = runPreparedComponentTask task >>= requireRight
      reverseAcquire <- independent
      firstB <- reverseAcquire Nothing selectionB >>= requireRight >>= finish
      reverseTask <- reverseAcquire (Just firstB) selectionAB >>= requireRight
      assert (length (preparedComponentTaskPending reverseTask) == 1)
        "B to A+B scheduled a completed component or its shared workers"
      fromB <- finish reverseTask
      assertPreserved "growth replaced B or its shared workers" firstB fromB
      -- Re-decode the defining interface. Reusing the same Core Ids would
      -- let process-local identity leak into the comparison undetected.
      coldCache <- newFatIfaceCache
      jointSelection <- selectFrom coldCache (rootB :| [rootA,rootB])
      cold <- independent
      joint <- cold Nothing jointSelection >>= requireRight >>= finish
      full <- roster jointSelection joint
      onlyA <- roster selectionA first
      onlyB <- roster selectionB firstB
      let singles = Map.union onlyA onlyB
      assert (singles == full && Map.isSubmapOf onlyB full)
        "singleton demand changed HOME group coordinates, symbols or qualified edges"
      canonical <- requireRight (project (preparedComponentModules joint))
      reverseProgram <- requireRight (project (preparedComponentModules fromB))
      assert (incremental == canonical && reverseProgram == canonical)
        "growth order changed the projected HOME program"
      forM_ [grown,fromB] $ \result -> do
        actual <- roster selectionAB result
        assert (actual == full) "growth changed HOME group coordinates, symbols or qualified edges"

      -- Mutate a retained singleton as if its first component were renumbered
      -- after filtering. Keep all its actual group contents and edges intact.
      (early,late) <- case map fatComponentOrdinal (fatSelectionComponents selectionAB) of
        [x,y] | x < y -> pure (x,y)
        _ -> fail "expected two ordered HOME component ordinals"
      let part = PreparedUnitOrigin (fatSelectionVersion selectionAB) . OriginalComponent
          later = Map.filterWithKey (\(origin,_) _ -> origin == part late) singles
          renumbered = Map.mapKeys (\(_,index) -> (part early,index)) later
      assert (not (Map.null later) && Map.isSubmapOf later full && not (Map.isSubmapOf renumbered full))
        "roster comparison missed renumbering after filtering"
      let projected = fmap concat . mapM (Projection.projectPreparedModuleGroups context)
      eagerGroups <- requireRight (projected [eager])
      jointGroups <- requireRight (projected (preparedComponentModules joint))
      let jointGraph = preparedGraph context (preparedComponentModules joint)
          equivalent = sameGroups (preparedGraph context [eager]) jointGraph eagerGroups
      assert (length eagerGroups == Map.size full)
        ("HOME group count mismatch " ++ show (length eagerGroups,Map.size full))
      either fail pure (equivalent jointGroups)

      private <- verifyHomePreparation context environment summary original root eager eagerGroups
      let recoverPrivate name = do
            selected <- select (name :| [])
            task <- acquire Nothing selected >>= requireRight
            completed <- finish task
            let found = concatMap pmYieldSites (preparedComponentModules completed)
            assert (map ysOrdinal found == [0,1])
              ("missing private pair in " ++ show (occNameString (nameOccName name), map ysOrigin found))
            pure [(ysOrigin s,ysSite s) | s <- found]
      observed <- recoverPrivate (root "throughPrivate")
      other <- recoverPrivate (exported otherNames "localAnswer")
      assert (map (\s -> (ysOrigin s,ysSite s)) (pmYieldSites private) == observed
          && Set.size (Set.fromList (map fst (observed ++ other))) == 2
          && Set.size (Set.fromList (map snd (observed ++ other))) == 4)
        ("site identity or owner changed between preparations " ++ show (observed,other))

      let privateEdges = Set.toList (fst jointGraph)
          redirect before after group =
            let body = Wire.projectedBody group
                swap ref | Wire.globalIdentity ref == before = ref { Wire.globalIdentity = after }
                         | otherwise = ref
            in group { Wire.projectedBody =
                 body { Wire.projectedGlobals = map swap (Wire.projectedGlobals body) } }
          redirected = [changed | before <- privateEdges, after <- privateEdges, before /= after
                       , let changed = map (redirect before after) jointGroups, changed /= jointGroups]
      assert (not (null redirected) && all (isLeft . equivalent) redirected)
        "comparison missed a redirected private reference"
      let alterSites f group =
            let body = Wire.projectedBody group
            in if null (Wire.projectedSites body) then group
               else group { Wire.projectedBody = body { Wire.projectedTypes = f (Wire.projectedTypes body) } }
          redirectTemplate Wire.TypeConstructorTemplate{} = Wire.TypeConstructorTemplate (Wire.ConstructorId 0)
          redirectTemplate node = node
          changedSlots graph = graph { Wire.typeGraphNodes = fmap redirectTemplate (Wire.typeGraphNodes graph) }
          changedOrder graph = graph { Wire.typeGraphEdges = fmap reverse (Wire.typeGraphEdges graph) }
          -- Moving a template past the end preserves the abstract graph,
          -- but node slots on the wire are implicit list positions.
          sparse graph = case [i | (i,Wire.TypeConstructorTemplate{}) <-
                                 IntMap.toList (Wire.typeGraphNodes graph)] of
            [] -> graph
            old:_ ->
              let end = IntMap.size (Wire.typeGraphNodes graph)
                  move k = if k == old then end else k
                  retarget (role,Wire.TypeNodeId k) =
                    (role,Wire.TypeNodeId (fromIntegral (move (fromIntegral k))))
              in graph
                { Wire.typeGraphNodes = IntMap.mapKeys move (Wire.typeGraphNodes graph)
                , Wire.typeGraphEdges = IntMap.mapKeys move (fmap (map retarget) (Wire.typeGraphEdges graph)) }
      assert (isLeft (equivalent ((head jointGroups) { Wire.projectedBinders = [] } : jointGroups)))
        "comparison missed an extra empty group"
      forM_ [changedSlots,changedOrder,sparse] $ \mutate ->
        assert (isLeft (equivalent (map (alterSites mutate) jointGroups)))
          "comparison missed a changed constructor slot, edge order or sparse type graph"
      forM_ [first,firstB,grown,fromB] $ \result -> do
        actual <- requireRight (projected (preparedComponentModules result))
        assert (all (`elem` jointGroups) actual)
          "an independently prepared group changed its body or qualified references"

      nextRequest <- newPreparedComponentUnitsPreparer environment owners bodies
      nextTask <- nextRequest Nothing selectionAB >>= requireRight
      next <- runPreparedComponentTask nextTask >>= requireRight
      assertPreserved "cross-request consumed-authority cache re-prepared actual units" grown next
      bracket (lookupEnv "TIDEPOOL_DISABLE_BODY_REUSE")
        (maybe (unsetEnv "TIDEPOOL_DISABLE_BODY_REUSE") (setEnv "TIDEPOOL_DISABLE_BODY_REUSE")) $ \_ -> do
          setEnv "TIDEPOOL_DISABLE_BODY_REUSE" "1"
          disabled <- newPreparedComponentUnitsPreparer environment owners bodies
          disabledTask <- disabled (Just grown) selectionAB >>= requireRight
          assert (length (preparedComponentTaskPending disabledTask) == 3)
            "disabled-reuse work control did not schedule both bodies and workers"
          fresh <- runPreparedComponentTask disabledTask >>= requireRight
          assert (all (\(key,unit) -> maybe False (not . samePreparedUnit unit)
              (Map.lookup key (preparedComponentUnitRows fresh)))
              (Map.toList (preparedComponentUnitRows grown)))
            "actual-object work observer could not detect forced fresh preparation"
      pure (fat,owners,bodies,selectionA,selectionAB,first,grown)
    -- A consumed sibling changes only its actual component variant. Keep the
    -- original selected Core and defining-context owner throughout the history.
    liftIO (appendFile scope "\nversion :: Int\nversion = 23\n")
    changedB <- reload
    replacedB <- liftIO $ do
      acquire <- newPreparedComponentUnitsPreparer changedB owners bodies
      task <- acquire (Just grown) selectionAB >>= requireRight
      key <- case preparedComponentTaskPending task of
        [pendingB] -> pure (preparedUnitTaskKey pendingB)
        _ -> fail "changed B authority broadly invalidated A or reused stale B"
      stale <- maybe (fail "authority edit changed B's source or declaring context") pure
        (Map.lookup key (preparedComponentUnitRows grown))
      let substitute = Map.insert key stale (preparedComponentTaskKnown task)
      assert (isLeft (finishPreparedComponentTask task substitute))
        "an old B body completed a pending B under changed site authority"
      current <- runPreparedComponentTask task >>= requireRight
      assertPreserved "changed B authority replaced A" first current
      assertReplaced "changed B authority retained the old actual unit" grown current
      pure current
    liftIO (appendFile actor "\nversion :: Int\nversion = 29\n")
    changedA <- reload
    liftIO $ do
      acquire <- newPreparedComponentUnitsPreparer changedA owners bodies
      task <- acquire (Just replacedB) selectionAB >>= requireRight
      assert (length (preparedComponentTaskPending task) == 1)
        "changed A authority broadly invalidated B or reused stale A"
      current <- runPreparedComponentTask task >>= requireRight
      assertReplaced "changed A authority retained the old actual unit" replacedB current
      let firstKeys = Map.keysSet (preparedComponentUnitRows first)
          retainedB = Map.withoutKeys (preparedComponentUnitRows replacedB) firstKeys
      assert (all (\(key,unit) -> maybe False (samePreparedUnit unit)
          (Map.lookup key (preparedComponentUnitRows current))) (Map.toList retainedB))
        "changed A authority replaced the already refreshed B variant"
      validatePreparedComponents current
      -- The original exact selection can still be queried; no roster cache or
      -- alternate compiler issuer was introduced by the history itself.
      assert (fatSelectionVersion selectionA == fatSelectionVersion selectionAB)
        "growth changed the captured original version"
      _ <- lookupFatIfaceComponents changedA fat (fatOriginalOwner (fatSelectionVersion selectionA)) [rootA]
      pure ()
  where
    -- Resolve GHC uniques against the entire prepared roster before comparing runs.
    roster selection completed = do
      validatePreparedComponents completed
      let origin = PreparedUnitOrigin (fatSelectionVersion selection)
          parts = origin ConstructorWorkers : map (origin . OriginalComponent . fatComponentOrdinal)
            (fatSelectionComponents selection)
          units = Map.elems (preparedComponentUnitRows completed)
          modules = preparedComponentModules completed
          identities = Projection.preparedTopIdentityBindings modules
          byUnique = Map.mapKeys (getKey . nameUnique) identities
          edges = Map.fromList
            [ (varName binder, (Set.fromList [target | ref <- refs, Just target <- [Map.lookup (getKey ref) byUnique]]
                               , Set.fromList (map Projection.referenceSymbol external)))
            | unit <- Map.elems (preparedComponentUnitRows completed)
            , (binder,refs,external) <- concat (preparedUnitReferences unit) ]
      assert (length parts == length units && Set.fromList parts == Set.fromList (map preparedUnitOrigin units))
        "prepared HOME origins differ from workers and selected components"
      pure (Map.fromList
        [ ((part,index), [(identities Map.! name, edges Map.! name)
                         | (binding,_) <- pmBindings view, binder <- Projection.topBinders binding
                         , let name = varName binder])
        | unit <- units, let part = preparedUnitOrigin unit
        , (index,view) <- preparedBindingGroups (preparedUnitModule unit) ])
    -- Cancellation occurs after the actual authority-validated body-cache
    -- commit and before its result can enter recovery. The real executor joins
    -- the blocked child; no prepared unit or consumed witness is manufactured.
    cancelAfterPreparation task = do
      completed <- newEmptyMVar
      never <- newEmptyMVar :: IO (MVar ())
      done <- newEmptyMVar
      let grant = either error id (compilerExecutionGrant 1)
          action = withCompilerExecutor (const (pure ())) grant (\executor ->
            runCompilerTasks executor (\pending -> do
              unit <- runPreparedUnitTask pending >>= requireRight
              putMVar completed unit
              readMVar never
              pure unit) (\_ _ -> fail "cancelled site result reached incorporation") [task])
              >>= finishCompletion
          observe cell = timeout 30000000 (readMVar cell) >>= maybe
            (fail "site component cancellation did not settle") pure
      bracket (forkFinally action (putMVar done)) killThread $ \thread -> do
        unit <- observe completed
        killThread thread
        outcome <- observe done
        assert (case outcome of
          Left failure -> fromException failure == Just ThreadKilled
          Right _ -> False) "site cancellation lost its asynchronous outcome"
        pure unit
    describe FatIfaceComponents{} = "ready"
    describe (FatIfaceComponentsMissing reason) = show reason
    describe (FatIfaceComponentsLoadFailure _ reason) = reason
    assertPreserved message previous current = assert
      (all (\(key,unit) -> maybe False (samePreparedUnit unit)
        (Map.lookup key (preparedComponentUnitRows current)))
        (Map.toList (preparedComponentUnitRows previous))) message
    assertReplaced message previous current = assert
      (length [() | (key,unit) <- Map.toList (preparedComponentUnitRows previous)
        , Just next <- [Map.lookup key (preparedComponentUnitRows current)]
        , not (samePreparedUnit unit next)] == 1) message
    project = Projection.projectPreparedTarget context
    context = Projection.ProjectionContext
        { Projection.projectionProfile = "ghc-9.12-prepared-stg"
        , Projection.projectionToolchain = "ghc-9.12.2"
        , Projection.projectionTarget = Wire.TargetDescriptor Wire.X86_64 Wire.LittleEndian 64 64 "sysv64" []
        , Projection.projectionRetainedGenerations = mempty
        , Projection.projectionCurrentOriginals = mempty
        , Projection.projectionEntry = Wire.SymbolIdentity "main" "SiteComponentFixture" "value" "answerA" Nothing
        , Projection.projectionAuxiliaryRoots = [Wire.SymbolIdentity "main" "SiteComponentFixture" "value" "answerB" Nothing]
        , Projection.projectionFormattingAuthority = Nothing
        , Projection.projectionTimeAuthority = Nothing
        , Projection.projectionJsonAuthority = Nothing
        , Projection.projectionTextUnit = Nothing }

requireRight :: Show failure => Either failure value -> IO value
requireRight = either (fail . show) pure

verifyHomePreparation :: Projection.ProjectionContext -> HscEnv -> ModSummary -> FinalizedModule
  -> (String -> Name) -> PreparedModule -> [Wire.ProjectedGroup] -> IO PreparedModule
verifyHomePreparation context environment summary original root eager eagerGroups = do
  -- Prepare the same roots through the HOME issuer. A cold request
  -- decodes the retained Core and visits the two units in reverse.
  captured <- captureFinalizedCore original >>= requireRight
  decoded <- decodeFinalizedCore environment (finalizedHomeModInfo original) (ms_location summary) captured >>= requireRight
  sitesEnvironment <- resolvePreparedSiteEnvironment environment
  let projected = fmap concat . mapM (Projection.projectPreparedModuleGroups context)
      rootA = root "answerA"
      rootB = root "answerB"
      plan = homePlan original
      restored = homePlan decoded
      required = maybe (fail "missing home unit") pure
      run unit = acquireHomeUnit sitesEnvironment environment (ms_location summary) Map.empty unit
        >>= runPreparedModuleTask
      unitFor outline name = do
        symbol <- maybe (fail "missing public symbol") pure (nameSymbolIdentity "value" name)
        selected <- required (homeUnitFor outline symbol)
        assert (Just (homeUnitKey selected) == (homeUnitKey <$> homeUnitForName outline name))
          "symbol and compiler Name selected different HOME components"
        pure selected
      prepare outline name = unitFor outline name >>= run
      workersFor outline = required (homeConstructorWorkers outline) >>= run
  firstA <- prepare plan rootA
  worker <- workersFor plan
  afterA <- prepare plan rootB
  coldB <- prepare restored rootB
  afterB <- prepare restored rootA
  coldWorker <- workersFor restored
  let ordered = [firstA, worker, afterA]
      reversed = [coldB, afterB, coldWorker]
      ascending = sortOn Wire.projectedOriginalOrdinal
      coordinates = map Wire.projectedOriginalOrdinal
      width = fromIntegral (homePlanGroupCount plan + 1)
      slots body = map fst (preparedBindingsWithOrdinals body)
      valid firstUnit others = validateHomeUnits (firstUnit :| others)
  assert (valid firstA [worker,afterA] && valid coldB [afterB,coldWorker]
      && not (valid firstA [worker,coldB])
      && not (valid firstA [firstA]) && not (valid firstA [eager])
      && not (valid (filterPreparedBindings (const True) firstA) []))
    "HOME selection mixed distinct issuers, duplicate, package or filtered units"
  forM_ ordered $ \body -> do
    offset <- case pmHomeUnit body of
      Just ConstructorWorkers -> pure 0
      Just (OriginalComponent anchor) -> pure (fromIntegral anchor + 1)
      Nothing -> fail "selected unit lost its HOME issuer"
    assert (slots body == zipWith (\i _ -> offset + i * width) [0..] (pmBindings body))
      "HOME STG positions depend on selection rank"
    forM_ (preparedBindingGroups body) $ \(slot,view) ->
      assert (slots view == [slot] && not (pmHasOriginalRoster view))
        "binding view lost its assigned slot or acquired a complete roster"
  forM_ [(plan,ordered),(restored,reversed)] $ \(issuer,units) -> do
    let originalBinds = cg_binds (finalizedTidyGuts (homePlanOriginal issuer))
        sourceNames = Set.fromList (map varName (bindersOfBinds originalBinds))
        localNames = Map.unions (map pmStableTopSpellings units)
    assert (not (Set.null (Set.intersection (Map.keysSet localNames) sourceNames))
        && not (Map.null (Map.withoutKeys localNames sourceNames)))
      "HOME fixture lost private anchors or floated STG helpers"
    forM_ units $ \body -> forM_ (concatMap (Projection.topBinders . fst) (pmBindings body)) $ \binder -> do
      let name = varName binder
      unless (isExternalName name) $ do
        assert (Map.member name (pmStableTopSpellings body) && not (isJust (preparedExpectedEntry body binder)))
          "an internal top lost its spelling or acquired a public declaration"
        let expected = if Set.member name sourceNames then pmHomeUnit body else Nothing
        assert ((homeUnitKey <$> homeUnitForName issuer name) == expected)
          "generated STG helper and original private Core identities were confused"
  freshGroups <- requireRight (projected ordered)
  replayed <- requireRight (projected reversed)
  assert (length freshGroups == Set.size (Set.fromList (coordinates freshGroups))
      && ascending freshGroups == ascending replayed)
    "reversing demand through retained Core changed global coordinates or emitted bodies"
  either fail pure (sameGroups (preparedGraph context [eager]) (preparedGraph context ordered) eagerGroups freshGroups)
  -- Keep the eager reference above independent of the partition. A complete
  -- HOME product has a stronger contract. Neither relabelling nor rebasing is
  -- allowed when both typed-site components share its one acquisition arena.
  forM_ [("fresh",original),("retained",decoded)] $ \(origin,source) -> do
    whole <- acquirePreparedModuleWithSiteEnvironment sitesEnvironment environment
      (ms_location summary) Map.empty source >>= runPreparedModuleTask
    let selected = Set.fromList (coordinates freshGroups)
    exact <- requireRight (Projection.projectPreparedModuleGroupsSelected context whole (Just selected))
    assert (pmCoverage whole == CompleteSourceModule && pmHasOriginalRoster whole
        && slots whole == Set.toAscList (Set.fromList (slots whole))
        && exact == ascending freshGroups)
      ("complete HOME preparation changed workers, private names, sites or group coordinates " ++ show
        (origin,coordinates exact,Set.toAscList selected,
          [Wire.projectedOriginalOrdinal a | (a,b) <- zip exact (ascending freshGroups), a /= b]))
  privateBefore <- prepare plan (root "throughPrivate")
  privateAfter <- prepare restored (root "throughPrivate")
  let ids = map (\s -> (ysOrigin s, ysSite s)) . pmYieldSites
  assert (map ysOrdinal (pmYieldSites privateBefore) == [0,1] && ids privateBefore == ids privateAfter)
    ("cold decode changed a private helper's site identity " ++ show (ids privateBefore,ids privateAfter))

  whole <- prepareModuleWithSiteEnvironment sitesEnvironment environment (ms_location summary) Map.empty original
  assert (all (\site -> elem site (ids whole)) (ids privateBefore))
    "complete and selected preparation disagreed about a private site"

  -- Projection must discover the public edge before requesting its target.
  viaPublic <- prepare plan (root "throughPublic")
  forward <- requireRight (projected [viaPublic])
  let references = map Wire.globalIdentity (concatMap (Wire.projectedGlobals . Wire.projectedBody) forward)
  assert (valid viaPublic [firstA] && pmHomeUnit viaPublic /= pmHomeUnit firstA && null (ids viaPublic)
      && elem (Projection.projectionEntry context) references
      && notElem (Projection.projectionEntry context) (concatMap Wire.projectedBinders forward))
    "a same-owner public reference disappeared or silently supplied its definition"
  pure privateBefore

-- Resolve private names by following actual ordered STG references from
-- public binders, including uses that disappear from projected slots.
-- Compare the complete projected bodies under the resulting bijection.
type PreparedGraph = (Set.Set Wire.SymbolIdentity,Map.Map Wire.SymbolIdentity [Wire.SymbolIdentity])

preparedGraph :: Projection.ProjectionContext -> [PreparedModule] -> PreparedGraph
preparedGraph context views =
  let names = Projection.preparedTopIdentityBindings views
      byUnique = Map.mapKeys (getKey . nameUnique) names
      private = Set.fromList [symbol | (name,symbol) <- Map.toList names, not (isExternalName name)]
      local = Map.fromList
        [ (names Map.! varName binder,[target | ref <- refs, Just target <- [Map.lookup (getKey ref) byUnique]])
        | view <- views, (binder,refs) <- Projection.preparedModuleReachFacts context view ]
  in (private,local)

sameGroups :: PreparedGraph -> PreparedGraph
  -> [Wire.ProjectedGroup] -> [Wire.ProjectedGroup] -> Either String ()
sameGroups (privateA,stgA) (privateB,stgB) as bs = do
  unless (length as == length bs && unique as a && unique bs b) (Left "invalid projected group roster")
  unless (public == Map.keysSet b Set.\\ privateB)
    (Left ("public anchor mismatch " ++ show (public,Map.keysSet b Set.\\ privateB)))
  walk Map.empty [(symbol,symbol) | symbol <- Set.toList public]
  where
    byBinder groups = Map.fromList [(name,g) | g <- groups, name <- Wire.projectedBinders g]
    unique groups m = all (not . null . Wire.projectedBinders) groups
      && Map.size m == sum (map (length . Wire.projectedBinders) groups)
    a = byBinder as
    b = byBinder bs
    public = Map.keysSet a Set.\\ privateA
    edges = map Wire.globalIdentity . Wire.projectedGlobals . Wire.projectedBody
    refs stg name g = (Wire.projectedBinders g,stg Map.! name,edges g)
    graph = map (\g -> (map Wire.symbolOccurrence (Wire.projectedBinders g),map Wire.symbolOccurrence (edges g)))
    mismatch known why = Left (why ++ "\nmatched " ++ show (Map.toList known)
      ++ "\neager " ++ show (graph as) ++ "\ncomponent " ++ show (graph bs))
    walk known ((x,y):rest)
      | Just found <- Map.lookup x known =
          if found == y then walk known rest else mismatch known ("conflicting reference " ++ show (x,y,found))
      | Just left <- Map.lookup x a, Just right <- Map.lookup y b =
          let (bindersA,localA,slotsA) = refs stgA x left
              (bindersB,localB,slotsB) = refs stgB y right
              pairs = [(bindersA,bindersB),(localA,localB),(slotsA,slotsB)]
          in if Set.member x privateA == Set.member y privateB && all (\(l,r) -> length l == length r) pairs
             then walk (Map.insert x y known) (concatMap (uncurry zip) pairs ++ rest)
             else mismatch known ("visibility or slot mismatch " ++ show (left,right,pairs))
      | x == y && Map.notMember x a && Map.notMember y b = walk known rest
      | otherwise = mismatch known ("unresolved global " ++ show (x,y))
    walk known [] = do
      unless (Map.keysSet known == Map.keysSet a && Map.size known == Map.size b
        && Set.fromList (Map.elems known) == Map.keysSet b) (mismatch known "incomplete correspondence")
      forM_ as $ \g -> do
        let expected = rename known g
            actual = [eraseOrdinal h | h <- bs, Wire.projectedBinders h == Wire.projectedBinders expected]
        unless (map (sameBody expected) actual == [True]) (mismatch known
          ("group mismatch for " ++ show (Wire.projectedBinders expected)))
    eraseOrdinal g = g { Wire.projectedOriginalOrdinal = 0 }
    rename known g =
      let symbol x = Map.findWithDefault x x known
          top (Wire.TopBinding name binding) = Wire.TopBinding (symbol name) binding
          group (Wire.NonRecursive x) = Wire.NonRecursive (top x)
          group (Wire.Recursive xs) = Wire.Recursive (map top xs)
          reference row = row { Wire.globalIdentity = symbol (Wire.globalIdentity row) }
          body = Wire.projectedBody g
      in (eraseOrdinal g)
           { Wire.projectedBinders = map symbol (Wire.projectedBinders g)
           , Wire.projectedBody = body
               { Wire.projectedGlobals = map reference (Wire.projectedGlobals body)
               , Wire.projectedBindings = map group (Wire.projectedBindings body) } }

-- Whole-module and component projections allocate local constructor and
-- type tables in different orders. Only the lifted site carriers in this
-- fixture need rebasing. Constrain their shape so every slot is accounted
-- for, including the executable constructor and the reply table.
sameBody :: Wire.ProjectedGroup -> Wire.ProjectedGroup -> Bool
sameBody left right = left == right ||
  case (Wire.projectedBindings a,Wire.projectedBindings b) of
    ([Wire.NonRecursive (Wire.TopBinding x u)], [Wire.NonRecursive (Wire.TopBinding y v)]) ->
      x == y && sameHeap u v
      && not (null (Wire.projectedSites a)) && null (Wire.projectedOperations a)
      && Wire.projectedJsonLayout a == Nothing
      && sortOn Wire.constructorIdentity ca == sortOn Wire.constructorIdentity cb
      && Set.size (Set.fromList (map Wire.constructorIdentity ca)) == length ca
      && length ra == length rb && and (zipWith sameReply ra rb)
      && sameTypes sameCtor roots (Wire.projectedTypes a) (Wire.projectedTypes b)
      && left { Wire.projectedBody = a
           { Wire.projectedBindings = Wire.projectedBindings b
           , Wire.projectedConstructors = cb
           , Wire.projectedConstructorReplies = rb
           , Wire.projectedTypes = Wire.projectedTypes b } } == right
    _ -> False
  where
    a = Wire.projectedBody left
    b = Wire.projectedBody right
    ca = Wire.projectedConstructors a
    cb = Wire.projectedConstructors b
    table = Map.fromList . zip (map Wire.ConstructorId [0..])
    ctorA = table ca
    ctorB = table cb
    sameCtor x y = case (Map.lookup x ctorA,Map.lookup y ctorB) of
      (Just p,Just q) -> p == q
      _ -> False
    sameHeap (Wire.HeapBinding i x) (Wire.HeapBinding j y) = i == j && sameRhs x y
    sameRhs (Wire.Constructor c xs) (Wire.Constructor d ys) = sameCtor c d && xs == ys
    sameRhs (Wire.Thunk i p xs u) (Wire.Thunk j q ys v) =
      (i,p,xs) == (j,q,ys) && sameExpr u v
    sameRhs _ _ = False
    sameExpr (Wire.Let (Wire.NonRecursive x) u) (Wire.Let (Wire.NonRecursive y) v) =
      sameHeap x y && sameExpr u v
    sameExpr x@Wire.Call{} y = x == y
    sameExpr _ _ = False
    ra = Wire.projectedConstructorReplies a
    rb = Wire.projectedConstructorReplies b
    sameReply (x,p) (y,q) = sameCtor x y && p == q
    -- Include auxiliary answer roots as well as site and reply roots.
    -- Their slots stay exact. Only nodes below these roots may move.
    roots = [ Wire.TypeNodeId (fromIntegral i)
            | (i, Wire.TypeRoot{}) <- IntMap.toAscList (Wire.typeGraphNodes (Wire.projectedTypes a)) ]

-- Walk all ordered role-labelled edges under one bijection, preserving
-- sharing and cycles across site and reply roots. Reject unvisited nodes.
sameTypes :: (Wire.ConstructorId -> Wire.ConstructorId -> Bool)
  -> [Wire.TypeNodeId] -> Wire.TypeGraph -> Wire.TypeGraph -> Bool
sameTypes sameCtor roots a b =
  complete a && complete b && walk Map.empty Set.empty (zip roots roots)
  where
    complete graph =
      let slots = [0 .. IntMap.size (Wire.typeGraphNodes graph) - 1]
      in IntMap.keys (Wire.typeGraphNodes graph) == slots && IntMap.keys (Wire.typeGraphEdges graph) == slots
    row graph (Wire.TypeNodeId slot) =
      (,) <$> IntMap.lookup (fromIntegral slot) (Wire.typeGraphNodes graph)
          <*> IntMap.lookup (fromIntegral slot) (Wire.typeGraphEdges graph)
    sameNode (Wire.TypeConstructorTemplate c) (Wire.TypeConstructorTemplate d) = sameCtor c d
    sameNode x y = x == y
    walk known used [] =
      Map.size known == IntMap.size (Wire.typeGraphNodes a)
      && Set.size used == IntMap.size (Wire.typeGraphNodes b)
    walk known used ((x,y):rest)
      | Just z <- Map.lookup x known = z == y && walk known used rest
      | Set.member y used = False
      | Just (p,es) <- row a x, Just (q,fs) <- row b y =
          sameNode p q && map fst es == map fst fs
          && walk (Map.insert x y known) (Set.insert y used) (zip (map snd es) (map snd fs) ++ rest)
      | otherwise = False
