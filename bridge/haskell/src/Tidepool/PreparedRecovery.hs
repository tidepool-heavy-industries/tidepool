-- | Exact dependency closure for closed programs. Session generation linking
-- remains a separate owner: this path never loads missing source-home bodies
-- from an interface left by an earlier edit.
module Tidepool.PreparedRecovery
  ( RecoveryFailure(..), RecoveryPublicationFailure(..), requirePreparedRecoveryPublication
  , RecoveredClosure(..), recoverPreparedClosure
  , newPreparedRecovery, newPreparedRecoveryWithPackageRoots, newPreparedRecoveryWithExecutor, newPreparedRecoveryWithDemand
  , PackageExpansions, emptyPackageExpansions, PackageExpansionWork, newPackageExpansionWork
  , freezePackageExpansions, rebasePackageExpansions, newPreparedRecoveryWithDemandAndReuse
  , PreparedRecovery, preparedRecoveryClosure, growPreparedRecovery
  , extendRecoveryDemand
  ) where

import Control.Exception (Exception, evaluate, throwIO)
import Control.Monad (unless, when, forM_)
import Data.IORef (IORef, writeIORef, atomicModifyIORef', modifyIORef', newIORef, readIORef)
import Data.List (find)
import Data.Map.Strict qualified as Map
import Data.Set qualified as Set
import Data.Maybe (isJust)
import Data.Word (Word64)
import GHC.Types.Unique.Set (disjointUniqSets, elementOfUniqSet, nonDetEltsUniqSet, addListToUniqSet)
import GHC.Types.Unique (Unique, getKey, getUnique)
import System.Environment (lookupEnv)
import GHC.Core.TyCo.Compare (eqType)
import GHC.Core.TyCo.Rep (Type)
import GHC.Core (CoreBind, bindersOfBinds)
import GHC.Driver.Env (HscEnv, hsc_home_unit)
import GHC.Unit.Home (isHomeUnit)
import GHC.Types.Id (idType)
import GHC.Types.Name (Name, nameModule_maybe, nameOccName)
import GHC.Types.Name.Occurrence (occNameString)
import GHC.Types.RepType (typePrimRep_maybe)
import GHC.Types.Var (Id, varName, varUnique)
import GHC.Unit.Module (moduleName, moduleNameString, moduleUnit)
import GHC.Unit.Types (Module, unitString)
import GHC.Utils.Outputable (ppr, showSDocUnsafe)
import Tidepool.ExecutionProjection
  ( PreparedReachability(..), ProjectionContext(..), PreparedReachUpdate(..), updatePreparedReachability, preparedReachabilityAfter
  , PreparedReferenceWorklist, discoverPreparedReferences
  , PreparedHomeSelection, prepareHomeSelection, homeRecoveryBasis, indexedHomeModules
  , PackageAuthorities, packageProjectionAuthorities, closedPackageReach, attachPackageReach
  , StaticPackageGraph, packageProjectionGraph, PreparedPackageProjection, ProjectionError, projectPreparedPackageProjection
  , ReferenceFact(..), preparedUnitRecoveryFacts, prepareHomeIndex, indexedPreparedSeedUniques
  , preparedTargetReferences, preparedRootIdentity, forceSymbol, topBinders )
import Tidepool.ExecutionSchema (SymbolIdentity(..))
import Tidepool.HostBindingAuthority (HostBindingRepresentation)
import Tidepool.FatIface
  ( FatIfaceCache, FatIfaceMissing, FatIfaceComponentLookup(..), OwnerInterfaceCache
  , OwnerInterfaceSnapshot, fatOriginalOwner, lookupFatIfaceComponents )
import Tidepool.PreparedStg
  ( PackagePreparationContext, packagePreparationEnvironment, newPreparedComponentUnitsPreparerWithPackages
  , PreparedBodyCache, PreparedModule, pmModule, RecoveredModuleFailure(..)
  , PreparedComponents, PreparedComponentTask, PreparedUnitKey, PreparedUnitTask, PreparedUnit
  , newPreparedComponentUnitsPreparer, preparedComponentTaskKnown, preparedComponentTaskPending
  , preparedUnitTaskKey, preparedUnitModule, samePreparedUnit, runPreparedUnitTaskWithTiming, finishPreparedComponentTask
  , PreparedBodySnapshot, packageComponentsSelected, packageComponentsCurrent, preparedUnitReferences, includesPreparedComponents
  , preparedComponentModules, preparedComponentUnitRows, preparedComponentVersion, validatePreparedComponents )
import Tidepool.CompilerExecution (CompilerExecutor, runCompilerWorklistWithAttempt)
import Tidepool.Resolve (ExactBodyLookup(..), recoverExactBody)
import Tidepool.PreparedBuiltins (deferredFunction, wiredInErrorKind)
import Tidepool.Timing (emitDetailPhase, emitCount, readTimingEnabled, timeSection, ReuseContext, TaskAttempt)

data RecoveryFailure
  = MissingImplementation Name FatIfaceMissing
  | InterfaceLoadingFailure Module String
  | IncompatibleImplementation Name String
  | UnsupportedExternalCapability Name
  | MissingHomeImplementation Name
  | DefiningPreparationFailure RecoveredModuleFailure
  deriving (Eq)

instance Show RecoveryFailure where
  show failure = case failure of
    MissingImplementation name reason ->
      "missing implementation " ++ renderName name ++ ": " ++ show reason
    InterfaceLoadingFailure owner reason ->
      "interface loading failure " ++ renderModule owner ++ ": " ++ reason
    IncompatibleImplementation name reason ->
      "incompatible implementation " ++ renderName name ++ ": " ++ reason
    UnsupportedExternalCapability name ->
      "unsupported external capability " ++ renderName name
    MissingHomeImplementation name ->
      "missing home implementation " ++ renderName name
    DefiningPreparationFailure reason ->
      "defining preparation failure: " ++ show reason
    where
      renderModule owner = unitString (moduleUnit owner) ++ ":"
        ++ moduleNameString (moduleName owner)
      renderName name = case nameModule_maybe name of
        Just owner -> renderModule owner ++ ":" ++ occNameString (nameOccName name)
        Nothing -> showSDocUnsafe (ppr name)

-- | Residuals are evidence, not an empty-map fallback. Projection retains
-- their global declarations, allowing corpus admission to report what remains.
data RecoveredClosure = RecoveredClosure
  { closureModules :: [PreparedModule]
  , closureHomeModules :: [PreparedModule]
  , closureComponentSelections :: [PreparedComponents]
  , closureFailures :: [RecoveryFailure]
  -- | Per-segment evidence of reuse from the request's immutable body-set
  -- memo. Reachability and accounting are never shared between targets.
  , closureFactCacheHits :: Int
  -- | Final target-local closure over the modules in 'closureModules'.
  , closureReachability :: PreparedReachability
  }

data RecoveryPublicationFailure = RecoveryPublicationFailure String [RecoveryFailure]
  deriving (Show)

instance Exception RecoveryPublicationFailure

-- Corpus recovery retains every residual. Executable publication cannot
-- proceed after a required interface or defining preparation failed.
requirePreparedRecoveryPublication :: String -> RecoveredClosure -> IO ()
requirePreparedRecoveryPublication target closure =
  case filter hardFailure (closureFailures closure) of
    [] -> pure ()
    failures -> throwIO (RecoveryPublicationFailure target failures)
  where
    hardFailure failure = case failure of
      InterfaceLoadingFailure{} -> True
      DefiningPreparationFailure{} -> True
      MissingImplementation{} -> False
      IncompatibleImplementation{} -> False
      UnsupportedExternalCapability{} -> False
      MissingHomeImplementation{} -> False

-- | One target's closed recovery state. The only continuation admits more
-- package roots under the same home graph, exact interfaces and authority.
-- State is captured immutably, so another target cannot inherit its attempts,
-- failures, prepared body sets or reachability.
data PreparedRecovery = PreparedRecovery
  { preparedRecoveryClosure :: RecoveredClosure
  , growPreparedRecovery :: [Id] -> IO PreparedRecovery
  }

-- | Coordinator elapsed work is summed over demand updates. Preparation
-- service sums independent task elapsed times and may exceed request elapsed
-- time under overlap; it is never an additive request-phase breakdown.
data Spent = Spent
  { spentFacts :: !Integer
  , spentReach :: !Integer
  , spentRefs :: !Integer
  , spentLookup :: !Integer
  , spentPrepare :: !Integer
  , spentRounds :: !Integer
  , spentPreparations :: !Integer
  }

-- | Acquire new exact components only when defining demand grows. Attempted
-- names include typed failures, so unavailable bodies terminate the worklist
-- without a retry limit. New CorePrep references re-enter this same loop.
--
-- 'cache' (fat-interface Core, keyed by defining module), 'ownerCache'
-- (an owner's already-read-and-typechecked defining interface) and
-- 'bodyCache' (the prepared bodies themselves; see
-- 'Tidepool.PreparedStg.prepareRecoveredBodies') are all caller-owned so a
-- resident daemon can hoist them to daemon lifetime across requests, with
-- eviction at the request boundary for a request's own target module and any
-- @Tidepool.Session.*@ module (the scoped eviction callback in app/Main.hs); a one-shot invocation instead passes a
-- fresh cache created just for this call.
recoverPreparedClosure :: HscEnv -> FatIfaceCache -> OwnerInterfaceCache
  -> PreparedBodyCache -> ProjectionContext -> [PreparedModule]
  -> IO RecoveredClosure
recoverPreparedClosure env cache ownerCache bodyCache context home = do
  recover <- newPreparedRecovery env cache ownerCache bodyCache context home
  recover (projectionEntry context)

-- | Each entry starts an isolated target closure; only immutable facts are
-- shared between targets. Use the package-root factory when continuing one.
newPreparedRecovery :: HscEnv -> FatIfaceCache -> OwnerInterfaceCache
  -> PreparedBodyCache -> ProjectionContext -> [PreparedModule]
  -> IO (SymbolIdentity -> IO RecoveredClosure)
newPreparedRecovery env cache ownerCache bodyCache baseContext home = do
  recover <- newPreparedRecoveryWithPackageRoots env cache ownerCache bodyCache
    baseContext home []
  pure (fmap preparedRecoveryClosure . recover)

-- | Share immutable facts between targets; continue only within one target.
-- Roots affect seeds and selection, not module facts. Authority remains fixed;
-- each unit issues facts once; site replacement rebuilds from current units.
-- Certified homes come only from admitted original products; package roots
-- come from the emitted-global demand of those exact original groups.
newPreparedRecoveryWithPackageRoots :: HscEnv -> FatIfaceCache -> OwnerInterfaceCache
  -> PreparedBodyCache -> ProjectionContext
  -> [PreparedModule] -> [Id] -> IO (SymbolIdentity -> IO PreparedRecovery)
newPreparedRecoveryWithPackageRoots = newPreparedRecoveryWithDemand Nothing (\_ _ _ -> pure [])

-- | All recovery jobs use the request's existing allowance. Module contexts
-- are acquired by its coordinator before lowering tasks enter the executor.
newPreparedRecoveryWithExecutor :: CompilerExecutor -> HscEnv -> FatIfaceCache -> OwnerInterfaceCache
  -> PreparedBodyCache -> ProjectionContext
  -> [PreparedModule] -> [Id] -> IO (SymbolIdentity -> IO PreparedRecovery)
newPreparedRecoveryWithExecutor executor = newPreparedRecoveryWithDemand (Just executor) (\_ _ _ -> pure [])

-- The demand owner projects only a quiescent component selection and returns
-- canonical package roots from actual executable globals. Root growth stays
-- on this same ledger and completion pump; it never rebuilds a target closure.
newPreparedRecoveryWithDemand :: Maybe CompilerExecutor
  -> (SymbolIdentity -> [Id] -> RecoveredClosure -> IO [Id])
  -> HscEnv -> FatIfaceCache -> OwnerInterfaceCache -> PreparedBodyCache
  -> ProjectionContext -> [PreparedModule] -> [Id]
  -> IO (SymbolIdentity -> IO PreparedRecovery)
newPreparedRecoveryWithDemand executor demand env cache ownerCache bodyCache context home =
  newPreparedRecoveryUsing Nothing (const (pure ())) Nothing executor
    (\entry roots closed _ -> demand entry roots closed) env cache ownerCache bodyCache
    (prepareHomeSelection context (prepareHomeIndex home))

-- The demand owner can project exactly this round's recovered package graph.
-- A checkpoint is offered only after current admission, and only this
-- round's projection can supply the graph published with a new expansion.
type ProjectPackageTarget = [HostBindingRepresentation] -> IO (Either ProjectionError PreparedPackageProjection)
type PackageDemand = SymbolIdentity -> [Id] -> RecoveredClosure -> ProjectPackageTarget -> IO [Id]

newPreparedRecoveryWithDemandAndReuse :: PackagePreparationContext -> PackageExpansionWork
  -> (SymbolIdentity -> IO ()) -> Maybe ReuseContext -> Maybe CompilerExecutor
  -> PackageDemand
  -> HscEnv -> FatIfaceCache -> OwnerInterfaceCache -> PreparedBodyCache
  -> PreparedHomeSelection -> [Id]
  -> IO (SymbolIdentity -> IO PreparedRecovery)
newPreparedRecoveryWithDemandAndReuse packages slot = newPreparedRecoveryUsing (Just (packages,slot))

newPreparedRecoveryUsing :: Maybe (PackagePreparationContext, PackageExpansionWork) -> (SymbolIdentity -> IO ()) -> Maybe ReuseContext -> Maybe CompilerExecutor
  -> PackageDemand -> HscEnv -> FatIfaceCache -> OwnerInterfaceCache
  -> PreparedBodyCache -> PreparedHomeSelection -> [Id] -> IO (SymbolIdentity -> IO PreparedRecovery)
newPreparedRecoveryUsing reusePackages checkDependency reuse executor demand env cache ownerCache bodyCache selection initialRoots = do
  timing <- readTimingEnabled
  checking <- isJust <$> lookupEnv "TIDEPOOL_RECOVERY_CHECK"
  let packages = fst <$> reusePackages
      (baseContext,homeIndex,homeReach,homeReferences) = homeRecoveryBasis selection
      home = indexedHomeModules homeIndex
      homeOwners = Set.fromList (map pmModule home)
      definingEnvironment owner = case packages of
        Just fixed | not (isHomeUnit (hsc_home_unit env) (moduleUnit owner)) -> packagePreparationEnvironment fixed
        _ -> env
      runJobs :: (Maybe TaskAttempt -> input -> IO output) -> (input -> IO ()) -> (input -> output -> IO [input]) -> [input] -> IO [output]
      runJobs action started completed inputs = case executor of
        Just shared -> runCompilerWorklistWithAttempt shared (\attempt -> action (Just attempt)) started completed inputs
        Nothing -> let loop [] outputs = pure (reverse outputs)
                       loop (input:pending) outputs = do
                         started input
                         output <- action Nothing input
                         additions <- completed input output
                         loop (pending ++ additions) (output:outputs)
                    in loop inputs []
  factsMemo <- newIORef Map.empty
  acquireBodies <- case packages of
    Nothing -> newPreparedComponentUnitsPreparer env ownerCache bodyCache
    Just fixed -> newPreparedComponentUnitsPreparerWithPackages fixed env ownerCache bodyCache
  pure $ \entry -> do
    let run roots carriedAttempts carriedDemand carriedModules carriedFailures carriedReach = do
          rootState <- newIORef roots
          pendingExpansion <- newIORef Nothing
          checks <- newIORef []
          let contextFor selectedRoots = baseContext
                { projectionEntry = entry
                , projectionAuxiliaryRoots = projectionAuxiliaryRoots baseContext
                    ++ map preparedRootIdentity selectedRoots }
              seedsFor context selectedRoots = nonDetEltsUniqSet (addListToUniqSet
                (indexedPreparedSeedUniques context homeIndex) (map varUnique selectedRoots))
          factHits <- newIORef (0 :: Int)
          spent <- newIORef (Spent 0 0 0 0 0 0 0)
          state <- newIORef RecoveryState
            { recoveryAttempted = carriedAttempts
            , recoveryDemand = carriedDemand
            , recoveryPrepared = carriedModules
            , recoveryFailures = carriedFailures
            , recoveryReach = carriedReach
            , recoveryDirty = Set.empty
            , recoveryVersions = Map.map (const 0) carriedDemand
            , recoveryRunning = Set.empty
            , recoveryNewUnits = []
            , recoveryRebuild = not (Map.null carriedModules)
            , recoveryReferences = homeReferences
            , recoveryLiveUnits = Map.empty
            , recoverySelections = Map.empty
            }
          let factsFor key unit = do
                memo <- readIORef factsMemo
                case Map.lookup key memo of
                  Just (previous,hit) | samePreparedUnit previous unit -> pure (hit, True)
                  _ -> do
                    let fresh = preparedUnitRecoveryFacts baseContext unit
                    atomicModifyIORef' factsMemo (\known ->
                      (Map.insert key (unit,fresh) known, ()))
                    pure (fresh, False)
              -- Both reference producers already exclude admitted tops.
              includeRoots selectedRoots reach references = Map.elems (Map.fromList
                [(varName binder, binder) | binder <- references ++ missingRoots])
                where
                  missingRoots = [binder | binder <- selectedRoots
                    , not (elementOfUniqSet (varUnique binder) (admittedTops reach))]
              charge update = modifyIORef' spent update
              recordLookup found = modifyIORef' state $ \current -> case found of
                ExactBody owner bodies ->
                  let previous = Map.findWithDefault Set.empty owner (recoveryDemand current)
                  in case extendRecoveryDemand previous bodies of
                    Nothing -> current
                    Just next -> current
                      { recoveryDemand = Map.insert owner next (recoveryDemand current)
                      , recoveryDirty = Set.insert owner (recoveryDirty current)
                      , recoveryVersions = Map.insertWith (+) owner 1 (recoveryVersions current)
                      }
                MissingExactBody name reason -> addFailure current (MissingImplementation name reason)
                BodyInterfaceFailure owner reason -> addFailure current (InterfaceLoadingFailure owner reason)
                BodyTypeMismatch _ name requested candidate detail -> addFailure current
                  (IncompatibleImplementation name ("requested type " ++ requested
                    ++ "; candidate type " ++ candidate ++ "; " ++ detail))
                UnsupportedBodyCapability name -> addFailure current (UnsupportedExternalCapability name)
                where addFailure current failure = current
                        { recoveryFailures = recoveryFailures current ++ [failure] }
              lookupNeeded binder = do
                let identity = preparedRootIdentity binder
                checkDependency identity
                modifyIORef' checks ((varName binder,identity):)
                lookupClassified binder
              lookupClassified binder
                | Just _ <- wiredInErrorKind binder = pure Nothing
                | Just _ <- deferredFunction binder = pure Nothing
                | Map.member (varName binder) (projectionCurrentOriginals baseContext) = pure Nothing
                | maybe False (`Set.member` homeOwners) (nameModule_maybe (varName binder)) = do
                    modifyIORef' state (\current -> current
                      { recoveryFailures = recoveryFailures current ++ [MissingHomeImplementation (varName binder)] })
                    pure Nothing
                | otherwise = Just <$> recoverExactBody (maybe env definingEnvironment (nameModule_maybe (varName binder))) cache binder
              acquireOwner current owner = do
                let version = Map.findWithDefault 0 owner (recoveryVersions current)
                selected <- lookupFatIfaceComponents (definingEnvironment owner) cache owner
                  (Set.toAscList (Map.findWithDefault Set.empty owner (recoveryDemand current)))
                task <- case selected of
                  FatIfaceComponents components -> acquireBodies (Map.lookup owner (recoveryPrepared current)) components
                  FatIfaceComponentsMissing reason -> pure (Left
                    (RecoveredModulePreparationFailure owner
                      ("original body set disappeared: " ++ show reason)))
                  FatIfaceComponentsLoadFailure _ reason -> pure (Left
                    (RecoveredModuleInterfaceFailure owner reason))
                pure (owner, version, task)
              -- Recompute target demand immediately on module completion. Other
              -- queued/running jobs remain on the same allowance; recursive
              -- demand never creates a second pool or a visited-owner shortcut.
              expand change = do
                current <- readIORef state
                selectedRoots <- readIORef rootState
                let context = contextFor selectedRoots
                    -- Incremental admission re-expands newly defined tops
                    -- already in the closure, including bare root references.
                    -- Only a replacement or a change to roots needs seeding.
                    seedList = case change of
                      UnitsChanged | not (recoveryRebuild current) -> []
                      _ -> seedsFor context selectedRoots
                    entries = [(preparedUnitModule unit,facts) | units <- Map.elems (recoveryLiveUnits current)
                        , (unit,facts) <- Map.elems units]
                    -- Replacement discards package facts and visits together.
                    -- HOME remains fixed throughout this recovery factory.
                    (priorReach,priorReferences,additions) = if recoveryRebuild current
                      then (homeReach,homeReferences,entries)
                      else (recoveryReach current,recoveryReferences current,recoveryNewUnits current)
                    modules = home ++ map fst entries
                (advance, reachMs) <- timeSection $ do
                  let admittedFacts = [facts | (_,(_,facts)) <- additions]
                  evaluate (updatePreparedReachability seedList (AdmitPreparedFacts admittedFacts) priorReach)
                let reach = preparedReachabilityAfter advance
                (references, refsMs) <- timeSection $ do
                  let referenceAdditions = [(prepared,references) | (prepared,(references,_)) <- additions]
                      (frontier,nextReferences) = discoverPreparedReferences context advance referenceAdditions
                        priorReferences
                  modifyIORef' state (\latest -> latest { recoveryReferences=nextReferences })
                  refs <- evaluate (includeRoots selectedRoots reach frontier)
                  _ <- evaluate (length refs)
                  when checking $ do
                    let expected = includeRoots selectedRoots reach (preparedTargetReferences context modules)
                        found = Set.fromList (map varName refs)
                    unless (all (\binder -> varName binder `Set.member` recoveryAttempted current
                        || varName binder `Set.member` found
                        || typePrimRep_maybe (idType binder) == Just []) expected) $
                      throwIO (userError ("recovery reachability diverged from identity selection: "
                        ++ show (length refs) ++ " vs " ++ show (length expected) ++ " references"))
                  pure refs
                let pending = filter (\binder -> varName binder `Set.notMember` recoveryAttempted current
                        && typePrimRep_maybe (idType binder) /= Just []) references
                modifyIORef' state (\latest -> latest
                  { recoveryReach = reach
                  , recoveryNewUnits = []
                  , recoveryRebuild = False
                  , recoveryAttempted = Set.union (recoveryAttempted latest) (Set.fromList (map varName pending))
                  })
                charge (\cost -> cost
                  { spentReach = spentReach cost + reachMs
                  , spentRefs = spentRefs cost + refsMs
                  , spentRounds = spentRounds cost + 1 })
                -- Interface/finder hydration is a compiler-context operation,
                -- not an independently acquired lowering input. Keep it on the
                -- coordinator while other immutable STG tasks may continue.
                (_, lookupMs) <- timeSection $ mapM_ (\binder -> do
                  found <- lookupNeeded binder
                  maybe (pure ()) recordLookup found) pending
                charge (\cost -> cost { spentLookup = spentLookup cost + lookupMs })
                selected <- readIORef state
                let dirty = Set.toAscList (recoveryDirty selected `Set.difference` recoveryRunning selected)
                acquired <- mapM (acquireOwner selected) dirty
                emitCount timing "prepared_recover_module_preparations" (fromIntegral (length acquired))
                modifyIORef' state (\latest -> latest
                  { recoveryDirty = recoveryDirty latest `Set.difference` Set.fromList dirty })
                jobs <- fmap concat $ mapM enqueueSelection acquired
                emitCount timing "prepared_recover_ready_width" (fromIntegral (length jobs))
                charge (\cost -> cost { spentPreparations = spentPreparations cost + fromIntegral (length jobs) })
                -- Cached newly selected units issue facts immediately. Continue
                -- coordinator demand before waiting for any unrelated task.
                after <- readIORef state
                additional <- if not (null (recoveryNewUnits after)) then expand UnitsChanged
                  else if Set.null (recoveryRunning after) && Set.null (recoveryDirty after)
                    then requestPackageDemand else pure []
                pure (jobs ++ additional)
              closureOf current hits = RecoveredClosure
                (home ++ concatMap preparedComponentModules (Map.elems (recoveryPrepared current)))
                home (Map.elems (recoveryPrepared current)) (recoveryFailures current) hits (recoveryReach current)
              requestPackageDemand = do
                current <- readIORef state
                mapM_ validatePreparedComponents (Map.elems (recoveryPrepared current))
                projectDemand Nothing current
              projectDemand offered current = do
                selectedRoots <- readIORef rootState
                hits <- readIORef factHits
                -- Late projections of another prefix cannot supply the graph
                -- for this call, even when both happen in the same demand loop.
                projected <- newIORef Nothing
                let closed = closureOf current hits
                    isHome component = isHomeUnit (hsc_home_unit env)
                      (moduleUnit (fatOriginalOwner (preparedComponentVersion component)))
                    projectTarget bindings = do
                      result <- projectPreparedPackageProjection bodyCache env bindings (symbolOccurrence entry)
                        selection (filter isHome (closureComponentSelections closed))
                        (filter (not . isHome) (closureComponentSelections closed)) (closureReachability closed) offered
                      forM_ result (writeIORef projected . packageProjectionGraph)
                      pure result
                discovered <- demand entry selectedRoots closed projectTarget
                observed <- readIORef projected
                modifyIORef' pendingExpansion
                  (fmap (\(fixed,slot,key,before,_) -> (fixed,slot,key,before,observed)))
                let rootsByName = Map.fromList [(varName binder,binder) | binder <- selectedRoots]
                    extended = Map.union rootsByName (Map.fromList [(varName binder,binder) | binder <- discovered])
                if Map.size rootsByName == Map.size extended then pure [] else do
                  modifyIORef' rootState (const (Map.elems extended))
                  emitCount timing "prepared_recover_package_root_additions"
                    (fromIntegral (Map.size extended - Map.size rootsByName))
                  case reusePackages of
                    Just (fixed,slot) | null selectedRoots && not checking
                      , all (packageName env) (Map.keys extended) -> do
                        let key = packageBoundary env baseContext extended current
                        candidate <- findPackageExpansion slot (matchesExpansion baseContext homeReach key current)
                        case candidate of
                          Just relation | let next = Map.elems extended
                            , all (\seed -> elementOfUniqSet seed (reachedUniques (recoveryReach current))
                                || elementOfUniqSet seed (reachedUniques (expansionReach relation)))
                                (seedsFor (contextFor next) next) -> do
                            valid <- packageComponentsCurrent fixed ownerCache bodyCache
                              (Map.elems (expansionComponents relation))
                            if not valid then miss fixed slot key current else do
                              mapM_ checkDependency (expansionChecks relation)
                              let restored = attachExpansion baseContext current relation
                              writeIORef state restored
                              emitCount timing "prepared_recover_package_expansion_hits" 1
                              projectDemand (expansionProjection relation) restored
                          _ -> miss fixed slot key current
                    _ -> writeIORef pendingExpansion Nothing >> expand RootsChanged
              miss fixed slot key current = do
                emitCount timing "prepared_recover_package_expansion_misses" 1
                writeIORef checks []
                writeIORef pendingExpansion (Just (fixed,slot,key,current,Nothing))
                expand RootsChanged
              admitUnit owner key unit = do
                current <- readIORef state
                let previous = Map.findWithDefault Map.empty owner (recoveryLiveUnits current)
                    unchanged = maybe False (samePreparedUnit unit . fst) (Map.lookup key previous)
                unless unchanged $ do
                  ((facts,hit),factsMs) <- timeSection $ do
                    result@(facts,_) <- factsFor key unit
                    _ <- evaluate (sum (map length (Map.elems (fst facts))))
                    _ <- evaluate (sum (map (length . snd) (snd facts)))
                    pure result
                  when hit (modifyIORef' factHits (+ 1))
                  charge (\cost -> cost { spentFacts = spentFacts cost + factsMs })
                  emitCount timing "prepared_recover_unit_fact_admissions" 1
                  let replaced = Map.member key previous
                  when replaced (emitCount timing "prepared_recover_unit_replacements" 1)
                  modifyIORef' state $ \latest -> latest
                    { recoveryLiveUnits = Map.insert owner (Map.insert key (unit,facts) previous) (recoveryLiveUnits latest)
                    , recoveryNewUnits = (preparedUnitModule unit,facts) : recoveryNewUnits latest
                    , recoveryRebuild = recoveryRebuild latest || replaced }
              enqueueSelection (owner,version,acquired) = case acquired of
                Left failure -> do
                  modifyIORef' state (\current -> current
                    { recoveryFailures=recoveryFailures current ++ [DefiningPreparationFailure failure] })
                  pure []
                Right plan -> do
                  let pending = preparedComponentTaskPending plan
                      known = preparedComponentTaskKnown plan
                      progress = SelectionProgress plan version known
                        (Map.fromList [(preparedUnitTaskKey task,UnitQueued) | task <- pending])
                  emitCount timing "prepared_recover_cached_units" (fromIntegral (Map.size known))
                  forM_ (Map.toAscList known) (\(key,prepared) -> admitUnit owner key prepared)
                  modifyIORef' state $ \current -> current
                    { recoverySelections=Map.insert owner progress (recoverySelections current)
                    , recoveryRunning=if null pending then recoveryRunning current else Set.insert owner (recoveryRunning current) }
                  settleSelection owner
                  pure [(owner,version,task) | task <- pending]
              settleSelection owner = do
                current <- readIORef state
                case Map.lookup owner (recoverySelections current) of
                  Just progress | all terminal (Map.elems (selectionPhases progress)) -> do
                    let result = if any failed (Map.elems (selectionPhases progress)) then Nothing
                          else Just (finishPreparedComponentTask (selectionPlan progress) (selectionCompleted progress))
                    modifyIORef' state $ \latest -> case result of
                      Just (Right prepared) -> latest
                        { recoveryPrepared=Map.insert owner prepared (recoveryPrepared latest)
                        , recoveryFailures=filter (not . preparationFailureFor owner) (recoveryFailures latest)
                        , recoveryRunning=Set.delete owner (recoveryRunning latest)
                        , recoveryDirty=if Map.lookup owner (recoveryVersions latest) /= Just (selectionVersion progress)
                            then Set.insert owner (recoveryDirty latest) else recoveryDirty latest }
                      Just (Left failure) -> latest
                        { recoveryFailures=recoveryFailures latest ++ [DefiningPreparationFailure failure]
                        , recoveryRunning=Set.delete owner (recoveryRunning latest) }
                      Nothing -> latest { recoveryRunning=Set.delete owner (recoveryRunning latest) }
                  _ -> pure ()
              terminal UnitCompleted = True
              terminal UnitFailed = True
              terminal _ = False
              failed UnitFailed = True
              failed _ = False
              started (owner,version,task) = do
                emitCount timing "prepared_recover_units_started" 1
                modifyIORef' state $ \current -> current
                  { recoverySelections=Map.adjust (\progress ->
                      if selectionVersion progress == version then progress
                        { selectionPhases=Map.insert (preparedUnitTaskKey task) UnitRunning (selectionPhases progress) }
                      else progress) owner (recoverySelections current) }
              complete (owner,version,task) (outcome,prepareMs) = do
                emitCount timing (case outcome of Right _ -> "prepared_recover_units_completed"; Left _ -> "prepared_recover_units_failed") 1
                charge (\cost -> cost { spentPrepare=spentPrepare cost + prepareMs })
                current <- readIORef state
                case Map.lookup owner (recoverySelections current) of
                  Just progress | selectionVersion progress == version -> do
                    let key = preparedUnitTaskKey task
                    next <- case outcome of
                      Right prepared -> do
                        admitUnit owner key prepared
                        pure progress
                          { selectionCompleted=Map.insert key prepared (selectionCompleted progress)
                          , selectionPhases=Map.insert key UnitCompleted (selectionPhases progress) }
                      Left failure -> do
                        modifyIORef' state (\latest -> latest
                          { recoveryFailures=recoveryFailures latest ++ [DefiningPreparationFailure failure] })
                        pure progress { selectionPhases=Map.insert key UnitFailed (selectionPhases progress) }
                    modifyIORef' state (\latest -> latest
                      { recoverySelections=Map.insert owner next (recoverySelections latest) })
                  _ -> pure ()
                settleSelection owner
                expand UnitsChanged
          forM_ (Map.toAscList carriedModules) $ \(owner,selected) ->
            forM_ (Map.toAscList (preparedComponentUnitRows selected)) $ \(key,prepared) -> admitUnit owner key prepared
          initialJobs <- expand RootsChanged
          _ <- runJobs
            (\attempt (_,_,task) -> timeSection (runPreparedUnitTaskWithTiming reuse attempt task)) started complete initialJobs
          settled <- readIORef state
          pending <- readIORef pendingExpansion
          forM_ pending $ \(fixed,slot,key,before,projection) -> do
            dependencies <- reverse <$> readIORef checks
            let relation = packageExpansion homeReach key before settled dependencies projection
            when (not (Map.null (recoveryPrepared settled)) && null (recoveryFailures settled)
                && all (packageName env . fst) dependencies
                && matchesExpansion baseContext homeReach key before relation) $ do
              live <- packageComponentsCurrent fixed ownerCache bodyCache (Map.elems (expansionComponents relation))
              when live $ do
                recordPackageExpansion slot relation
                emitCount timing "prepared_recover_package_expansion_stored" 1
          Spent factsTotal reachTotal refsTotal lookupTotal prepareTotal rounds preparations <- readIORef spent
          emitDetailPhase timing "prepared_recover" "prepared_recover_facts" factsTotal
          emitDetailPhase timing "prepared_recover" "prepared_recover_reach" reachTotal
          emitDetailPhase timing "prepared_recover" "prepared_recover_refs" refsTotal
          emitDetailPhase timing "prepared_recover" "prepared_recover_lookup" lookupTotal
          emitDetailPhase timing "prepared_recover" "prepared_recover_prepare_service" prepareTotal
          emitCount timing "prepared_recover_rounds" rounds
          emitCount timing "prepared_recover_unit_preparations" preparations
          hits <- readIORef factHits
          finalRoots <- readIORef rootState
          pure (PreparedRecovery (closureOf settled hits)
            (\extra -> run (Map.elems (Map.fromList
                [(preparedRootIdentity root, root) | root <- finalRoots ++ extra]))
              (recoveryAttempted settled) (recoveryDemand settled)
              (recoveryPrepared settled) (recoveryFailures settled) (recoveryReach settled)))
    run initialRoots Set.empty Map.empty Map.empty [] homeReach

-- Only the coordinator mutates demand, reachability and incorporation. Exact
-- versions fence late completions when another task grows an owner's body set.
type RecoveryUnitFacts = (PreparedModule, (Map.Map Word64 [ReferenceFact], [(Id,[Unique])]))
type LiveRecoveryUnit = (PreparedUnit, (Map.Map Word64 [ReferenceFact], [(Id,[Unique])]))

data RecoveryChange = RootsChanged | UnitsChanged

data RecoveryState = RecoveryState
  { recoveryAttempted :: Set.Set Name
  , recoveryDemand :: Map.Map Module (Set.Set Name)
  , recoveryPrepared :: Map.Map Module PreparedComponents
  , recoveryFailures :: [RecoveryFailure]
  , recoveryReach :: PreparedReachability
  , recoveryDirty :: Set.Set Module
  , recoveryVersions :: Map.Map Module Int
  , recoveryRunning :: Set.Set Module
  , recoveryNewUnits :: [RecoveryUnitFacts]
  , recoveryRebuild :: Bool
  , recoveryReferences :: PreparedReferenceWorklist
  , recoveryLiveUnits :: Map.Map Module (Map.Map PreparedUnitKey LiveRecoveryUnit)
  , recoverySelections :: Map.Map Module SelectionProgress
  }

-- A single successful package-only extension of a quiescent selection. The
-- checkpoint owns pure issued units. HOME facts, target roots, reachability,
-- failures and the dependency checker stay with the consuming request.
data PackageBoundary = PackageBoundary
  !PackageAuthorities !(Map.Map Name Type) !(Map.Map Module (Set.Set Name)) !(Set.Set Name)

data PackageExpansion = PackageExpansion
  { expansionBoundary :: !PackageBoundary
  , expansionComponents :: !(Map.Map Module PreparedComponents)
  , expansionDemand :: !(Map.Map Module (Set.Set Name))
  , expansionAttempts :: !(Set.Set Name)
  , expansionChecks :: ![SymbolIdentity]
  , expansionReach :: !PreparedReachability
  , expansionReached :: !(Set.Set Word64)
  , expansionNames :: !(Map.Map Name ())
  , expansionSymbols :: !(Map.Map SymbolIdentity ())
  , expansionProjection :: !(Maybe StaticPackageGraph)
  }

-- A worker's eight-actor history interleaves three recurring sets of
-- roots. Keep those plus one transient selection. This bounds the extra
-- reach and projected code per checkpoint without limiting valid demand.
-- The entries share the checkpoint's actual prepared units.
newtype PackageExpansions = PackageExpansions [PackageExpansion]

emptyPackageExpansions :: PackageExpansions
emptyPackageExpansions = PackageExpansions []

-- Concurrent publication can offer only the new selections. Replaying
-- inherited entries could resurrect an evicted or superseded selection.
data PackageExpansionWork = PackageExpansionWork !PackageExpansions !(IORef PackageExpansions)

newPackageExpansionWork :: PackageExpansions -> IO PackageExpansionWork
newPackageExpansionWork inherited = PackageExpansionWork inherited <$> newIORef emptyPackageExpansions

findPackageExpansion :: PackageExpansionWork -> (PackageExpansion -> Bool) -> IO (Maybe PackageExpansion)
findPackageExpansion (PackageExpansionWork (PackageExpansions prior) updates) accept = do
  PackageExpansions current <- readIORef updates
  pure (find accept (current ++ prior))

recordPackageExpansion :: PackageExpansionWork -> PackageExpansion -> IO ()
recordPackageExpansion (PackageExpansionWork _ updates) relation = do
  -- A checker may ignore its argument. Detach the ordered replay and the
  -- exclusion keys here so a retained symbol cannot carry its Id thunk.
  _ <- evaluate (foldl' (\() -> forceSymbol) () (expansionChecks relation))
  _ <- evaluate (Map.foldlWithKey' (\() symbol _ -> forceSymbol symbol) () (expansionSymbols relation))
  modifyIORef' updates (extendExpansions [relation])

freezePackageExpansions :: PackageExpansionWork -> IO PackageExpansions
freezePackageExpansions (PackageExpansionWork prior updates) = do
  PackageExpansions current <- readIORef updates
  evaluate (extendExpansions current prior)

-- A sibling can have independently prepared identical keys. Only the
-- declaring issuer and physical units selected by the joined checkpoint
-- may lend their expansion. A failed join discards just that proposal.
rebasePackageExpansions :: PackagePreparationContext -> OwnerInterfaceSnapshot -> PreparedBodySnapshot
  -> PackageExpansions -> PackageExpansionWork -> IO PackageExpansions
rebasePackageExpansions packages owners bodies prior@(PackageExpansions retained)
    (PackageExpansionWork _ updates) = do
  PackageExpansions current <- readIORef updates
  let selected = packageComponentsSelected packages owners bodies
      compatible relation = not (any (sameExpansionBoundary relation) retained)
        && all selected (expansionComponents relation)
  evaluate (extendExpansions (filter compatible current) prior)

extendExpansions :: [PackageExpansion] -> PackageExpansions -> PackageExpansions
extendExpansions [] previous = previous
extendExpansions additions (PackageExpansions previous) =
  let keep old = not (any (sameExpansionBoundary old) additions)
      kept = take 4 (additions ++ filter keep previous)
  -- Finish filtering now so no tail closes over unselected package state.
  in length kept `seq` PackageExpansions kept

sameExpansionBoundary :: PackageExpansion -> PackageExpansion -> Bool
sameExpansionBoundary a b = samePackageBoundary (expansionBoundary a) (expansionBoundary b)

samePackageBoundary :: PackageBoundary -> PackageBoundary -> Bool
samePackageBoundary (PackageBoundary authorities roots owners attempts) (PackageBoundary prior requested initial tried) =
  authorities == prior && owners == initial && attempts == tried
    && Map.size roots == Map.size requested && Map.isSubmapOfBy eqType roots requested

packageName :: HscEnv -> Name -> Bool
packageName env = maybe False (not . isHomeUnit (hsc_home_unit env) . moduleUnit) . nameModule_maybe

packageBoundary :: HscEnv -> ProjectionContext -> Map.Map Name Id -> RecoveryState -> PackageBoundary
packageBoundary env context roots current =
  PackageBoundary (packageProjectionAuthorities context) (Map.map idType roots)
    (recoveryDemand current) (Set.filter (packageName env) (recoveryAttempted current))

packageExpansion :: PreparedReachability -> PackageBoundary -> RecoveryState -> RecoveryState
  -> [(Name,SymbolIdentity)] -> Maybe StaticPackageGraph -> PackageExpansion
packageExpansion home key@(PackageBoundary _ roots _ _) before settled checks projection =
  PackageExpansion key (recoveryPrepared settled) (recoveryDemand settled)
    (Set.fromList (map fst checks)) (map snd checks) reach
    (reachedPackageTops before reach)
    (Map.fromList [(name,()) | (name,_) <- references])
    (Map.fromList [(symbol,()) | (_,symbol) <- references]) projection
  where
    references = concatMap uses units
    reach = closedPackageReach home (map getUnique (Map.keys roots)) (recoveryReach settled)
    units = [row | bucket <- Map.elems (recoveryLiveUnits settled), row <- Map.elems bucket]
    uses (unit,_) = [(varName binder, preparedRootIdentity binder)
      | group <- preparedUnitReferences unit, (binder,_,_) <- group]
      ++ [(varName (referenceBinder ref), referenceSymbol ref)
         | group <- preparedUnitReferences unit, (_,_,refs) <- group, ref <- refs]

-- Include bare package references whose bodies arrive only in the extension.
-- Compare the consumer's small reachable prefix against the package index.
reachedPackageTops :: RecoveryState -> PreparedReachability -> Set.Set Word64
reachedPackageTops current packages = Set.fromList
  [getKey unique | unique <- nonDetEltsUniqSet (reachedUniques (recoveryReach current))
    , unique `elementOfUniqSet` admittedTops packages]

matchesExpansion :: ProjectionContext -> PreparedReachability -> PackageBoundary -> RecoveryState -> PackageExpansion -> Bool
matchesExpansion context home boundary current relation =
  let packages = expansionReach relation
  in null (recoveryFailures current) && samePackageBoundary boundary (expansionBoundary relation)
    && Map.isSubmapOfBy (flip includesPreparedComponents) (recoveryPrepared current) (expansionComponents relation)
    && reachedPackageTops current packages == expansionReached relation
    && disjointUniqSets (admittedTops home) (reachedUniques packages)
    && Map.disjoint (projectionCurrentOriginals context) (expansionNames relation)
    && Map.disjoint (projectionRetainedGenerations context) (expansionSymbols relation)

attachExpansion :: ProjectionContext -> RecoveryState -> PackageExpansion -> RecoveryState
attachExpansion context current relation = current
  { recoveryDemand = expansionDemand relation
  , recoveryPrepared = expansionComponents relation
  , recoveryAttempted = Set.union (recoveryAttempted current) (expansionAttempts relation)
  , recoveryReach = attachPackageReach (recoveryReach current) (expansionReach relation)
  -- Only a further wave of demand needs the unit ledger. No reference map
  -- or target-specific visit state survives in the checkpoint.
  , recoveryLiveUnits = Map.map (Map.map (\unit -> (unit,preparedUnitRecoveryFacts context unit))
      . preparedComponentUnitRows) (expansionComponents relation)
  , recoveryRebuild = True
  }

data UnitPhase = UnitQueued | UnitRunning | UnitCompleted | UnitFailed

data SelectionProgress = SelectionProgress
  { selectionPlan :: PreparedComponentTask
  , selectionVersion :: Int
  , selectionCompleted :: Map.Map PreparedUnitKey PreparedUnit
  , selectionPhases :: Map.Map PreparedUnitKey UnitPhase
  }

preparationFailureFor :: Module -> RecoveryFailure -> Bool
preparationFailureFor owner (DefiningPreparationFailure failure) =
  recoveredFailureOwner failure == owner
preparationFailureFor _ _ = False

recoveredFailureOwner :: RecoveredModuleFailure -> Module
recoveredFailureOwner failure = case failure of
  RecoveredModuleFinderFailure owner _ -> owner
  RecoveredModuleInterfaceFailure owner _ -> owner
  RecoveredModulePreparationFailure owner _ -> owner

-- Each exact lookup has checked the requested type and its full Core groups.
-- Keep every sibling as demand. The defining interface owns the bodies and
-- restores canonical component order when we acquire the selected names.
extendRecoveryDemand :: Set.Set Name -> [CoreBind] -> Maybe (Set.Set Name)
extendRecoveryDemand previous bodies =
  let next = Set.union previous (Set.fromList (map varName (bindersOfBinds bodies)))
  in if Set.size next == Set.size previous then Nothing else Just next
