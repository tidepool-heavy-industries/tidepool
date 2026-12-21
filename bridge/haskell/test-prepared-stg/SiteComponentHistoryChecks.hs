module SiteComponentHistoryChecks (verifySiteComponentHistories) where

import Control.Monad (forM_, unless)
import Control.Monad.IO.Class (liftIO)
import Control.Concurrent (forkFinally, killThread)
import Control.Concurrent.MVar (MVar, newEmptyMVar, putMVar, readMVar)
import Control.Exception (AsyncException(ThreadKilled), bracket, fromException)
import Data.IntMap.Strict qualified as IntMap
import Data.List (sortOn)
import Data.Map.Strict qualified as Map
import Data.Maybe (isJust)
import Data.Set qualified as Set
import GHC
import GHC.Core (Bind(Rec))
import GHC.Driver.Env (hsc_HPT)
import GHC.Driver.Session (gopt_set, gopt_unset, updOptLevel)
import GHC.Types.Name (isExternalName, nameModule_maybe, nameOccName, nameUnique)
import GHC.Types.Name.Occurrence (occNameString)
import GHC.Types.Unique (getKey)
import GHC.Types.Var (varName)
import GHC.Unit.Home.ModInfo (lookupHpt)
import System.Directory (copyFile, createDirectoryIfMissing)
import System.Environment (lookupEnv, setEnv, unsetEnv)
import System.FilePath ((</>))
import System.Process (readProcess)
import System.Timeout (timeout)
import Tidepool.CompilerExecution (compilerExecutionGrant, withCompilerExecutor, runCompilerTasks)
import Tidepool.EffectSchema (ysSite)
import Tidepool.ExecutionProjection qualified as Projection
import Tidepool.ExecutionSchema qualified as Wire
import Tidepool.FatIface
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
    let root occurrence = case filter ((== occurrence) . occNameString . nameOccName) names of
          [name] -> name
          _ -> error ("missing genuine site root " ++ occurrence)
        rootA = root "answerA"
        rootB = root "answerB"
    (fat, owners, bodies, selectionA, selectionAB, first, grown) <- liftIO $ do
      fat <- newFatIfaceCache
      owners <- newOwnerInterfaceCache
      bodies <- newPreparedBodyCache
      let select roots = lookupFatIfaceComponents environment fat
            (maybe (error "site root has no defining owner") id (nameModule_maybe rootA)) roots >>= \case
              FatIfaceComponents selected -> pure selected
              other -> fail ("genuine site component selection failed: " ++ describe other)
      selectionA <- select [rootA]
      selectionB <- select [rootB]
      selectionAB <- select [rootA,rootB]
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
      cold <- independent
      joint <- cold Nothing selectionAB >>= requireRight >>= finish
      full <- roster selectionAB joint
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
      let later = Map.filterWithKey (\(part,_) _ -> part == Just late) singles
          renumbered = Map.mapKeys (\(_,index) -> (Just early,index)) later
      assert (not (Map.null later) && Map.isSubmapOf later full && not (Map.isSubmapOf renumbered full))
        "roster comparison missed renumbering after filtering"
      eagerTops <- Set.fromList <$> requireRight (Projection.preparedTopIdentities [eager])
      jointTops <- Set.fromList <$> requireRight (Projection.preparedTopIdentities (preparedComponentModules joint))
      let difference a b = map Wire.symbolOccurrence (Set.toList (Set.difference a b))
      putStrLn ("HOME Core groups=" ++ show (length groups) ++ " STG groups=" ++ show (Map.size full)
        ++ " eager-only=" ++ show (difference eagerTops jointTops)
        ++ " component-only=" ++ show (difference jointTops eagerTops))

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
      assert (length (preparedComponentTaskPending task) == 1)
        "changed B authority broadly invalidated A or reused stale B"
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
    requireRight :: Show failure => Either failure value -> IO value
    requireRight = either (fail . show) pure
    -- Candidate coordinates only. Resolve GHC uniques against the entire
    -- prepared roster before comparing runs. Nothing denotes shared workers.
    roster selection completed = do
      validatePreparedComponents completed
      let parts = Nothing : map (Just . fatComponentOrdinal) (fatSelectionComponents selection)
          modules = preparedComponentModules completed
          identities = Projection.preparedTopIdentityBindings modules
          byUnique = Map.mapKeys (getKey . nameUnique) identities
          edges = Map.fromList
            [ (varName binder, (Set.fromList [target | ref <- refs, Just target <- [Map.lookup (getKey ref) byUnique]]
                               , Set.fromList (map Projection.referenceSymbol external)))
            | unit <- Map.elems (preparedComponentUnitRows completed)
            , (binder,refs,external) <- concat (preparedUnitReferences unit) ]
      assert (length parts == length modules)
        "prepared HOME module count differs from workers and selected components"
      pure (Map.fromList
        [ ((part,index), [(identities Map.! name, edges Map.! name)
                         | (binding,_) <- pmBindings view, binder <- Projection.topBinders binding
                         , let name = varName binder])
        | (part,prepared) <- zip parts modules
        , (index,view) <- preparedBindingGroups prepared ])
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
    project modules = Projection.projectPreparedTarget
      Projection.ProjectionContext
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
        , Projection.projectionTextUnit = Nothing } modules
