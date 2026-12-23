{-# LANGUAGE LambdaCase #-}
{-# LANGUAGE PatternSynonyms #-}

-- | The request-local GHC handoff used to inspect the prepared program before
-- Tidepool commits to a cross-language execution schema.
--
-- This module deliberately retains GHC's stage-specific types.  It is an
-- internal compiler adapter, not the future serialized program model.
module Tidepool.PreparedStg
  ( PreparedModule, PreparedCoverage(..)
  , pmModule, pmIdentityResolver, pmCoverage, pmHasOriginalRoster, pmBindings, pmOriginalTopNames, pmStableTopSpellings, pmTagSigs, pmSitedSiblings, pmYieldSites, pmPreparedSites, pmTypeGraph, pmSiteRejections, pmRequestSiteTyCon
  , preparedBindingsWithOrdinals, preparedBindingGroups, filterPreparedBindings, emptyPreparedBindingView, preparedRejectsIntrinsic, preparedUsesSiteAuthority, preparedExpectedEntry
  , HomePlan, homePlan, homePlanOwner, homePlanOriginal, homePlanGroupCount
  , HomeUnit, homeUnitFor, homeUnitForName, homeConstructorWorkers, homeUnitKey, homeUnitGroupCount
  , HomeUnitFailure(..), acquireHomeUnit, pmHomeUnit, validateHomeUnits
  , prepareModule, PreparedModuleTask, acquirePreparedModule, runPreparedModuleTask
  , PreparedSiteEnvironment, resolvePreparedSiteEnvironment, preparedSiteDependenciesMatch, preparedSiteDependenciesEquivalent
  , acquirePreparedModuleWithSiteEnvironment, prepareModuleWithSiteEnvironment
  , SourcePreparation(..), preparedSourcePreparation, acquireSourceModule
  , PrivateDriver, tidyPrivateDriver, privateDriverGuts, privateDriverInstanceOwners, acquirePrivateDriver
  , RecoveredModuleInput(..)
  , RecoveredModuleFailure(..)
  , prepareRecoveredModule
  , prepareRecoveredBodies
  , PreparedBodyCache, newPreparedBodyCache, inheritPreparedBodyOwner, evictPreparedBodyMatching
  , HomeSharing(..), HomeOffer(..), certifyHomePreparation
  , HomeSupport, supportPlan, HomeWork(..), homeWorkFor
  , HomeAcquirer, HomeSource(..), prepareSourceHome, newPreparedExactHome, newPreparedCanonicalHome
  , ActiveOriginals, newActiveOriginals, OriginalLowering(IndependentOriginal), shareOriginalLowering
  , OriginalReceiver, ReboundOriginal, reboundOriginalBodies, OriginalInheritance(..), inheritOriginalVersion
  , PreparedBodySnapshot, mergePreparedBodySnapshots, preparedOriginalAllocations, freezePreparedBodyCache, thawPreparedBodyCache, restrictPreparedBodySnapshot, certifiedBodySnapshot, packagePreparedBodySnapshot
  , PreparedBodyReuse(..), newPreparedOriginalModuleTaskPreparer, newPreparedCanonicalModuleTaskPreparer, newPreparedCanonicalModuleTaskPreparerWithLookup
  , newPreparedBodyPreparer, newPreparedBodyTaskPreparer, PreparedBodyTask, runPreparedBodyTask
  , PreparedComponents, PreparedComponentTask, newPreparedComponentUnitsPreparer, newPreparedComponentUnitsPreparerWithPackages
  , PackagePreparationContext, PackagePreparationFailure(..), newPackagePreparationContext, packagePreparationEnvironment, samePackagePreparationContext
  , runPreparedComponentTask, PreparedUnitKey, PreparedUnitTask
  , PreparedUnitOrigin(..), FatPreparationUnit(..), preparedUnitOrigin
  , runPreparedUnitTaskWithTiming
  , preparedUnitTaskKey, preparedComponentTaskKnown, preparedComponentTaskPending
  , runPreparedUnitTask, finishPreparedComponentTask, preparedComponentUnitRows
  , PreparedUnit, preparedUnitModule, preparedUnitReferences, samePreparedUnit, preparedComponentUnits
  , preparedUnitProjections, retainPreparedUnitProjections, packageComponentsCurrent, packageComponentsSelected
  , preparedComponentModules, preparedComponentVersion, includesPreparedComponents, preparedComponentInterfaceBody, capturePreparedPackageInterfaces, validatePreparedComponents
  ) where

import Control.Applicative ((<|>))
import Control.Exception
  ( Exception, SomeAsyncException, SomeException, displayException, fromException
  , throwIO, try, evaluate )
import Control.Monad (unless, when, forM, forM_, foldM)
import Control.Concurrent.MVar (MVar, modifyMVar, modifyMVar_, newMVar, readMVar)
import Data.List (foldl', partition, sortOn)
import Data.List.NonEmpty (NonEmpty(..))
import Data.List.NonEmpty qualified as NE
import Data.Maybe (fromMaybe, listToMaybe, isJust)
import Data.IntMap.Strict qualified as IntMap
import Data.IntSet qualified as IntSet
import Data.IORef (newIORef, readIORef, writeIORef)
import Data.Map.Strict (Map)
import Data.Map.Strict qualified as Map
import Data.Set qualified as Set
import Data.Text (Text)
import Data.Text qualified as Text
import Data.Word (Word32, Word64)
import Data.Unique (Unique, hashUnique, newUnique)
import System.Mem.StableName (StableName, makeStableName)
import System.Environment (lookupEnv)
import GHC.Core.Lint (displayLintResults)
import GHC.Core (CoreBind, Bind(..), bindersOfBinds)
import GHC.Core.DataCon (dataConWorkId)
import GHC.Core.FVs (exprSomeFreeVars)
import GHC.Core.InstEnv (instEnvElts)
import GHC.Core.Lint.Interactive (interactiveInScope)
import GHC.Core.Opt.Pipeline.Types (CoreToDo(CorePrep))
import GHC.Core.Opt.Arity (etaExpand)
import GHC.Core.TyCo.Compare (eqType)
import GHC.Types.Id
  ( idArity, idType, idDmdSig, idCprSig, isDataConWorkId_maybe
  , setIdArity, setIdDmdSig, setIdCprSig )
import GHC.StgToCmm.Closure (importedIdLFInfo)
import GHC.StgToCmm.Types (LambdaFormInfo(..))
import GHC.Core.TyCon (TyCon, isDataTyCon, tyConDataCons)
import GHC.CoreToStg (coreToStg)
import GHC.CoreToStg.Prep (corePrepPgm)
import GHC.Driver.Config.Core.Lint (lintCoreBindings)
import GHC.Driver.Config.CoreToStg (initCoreToStgOpts)
import GHC.Driver.Config.CoreToStg.Prep
  (initCorePrepConfig, initCorePrepPgmConfig)
import GHC.Driver.Config.Stg.Pipeline (initStgPipelineOpts)
import GHC.Driver.Main (hscTidy)
import GHC.Driver.Env (HscEnv(..), hsc_home_unit, hsc_HPT, hsc_all_home_unit_ids)
import GHC.Unit.Home.ModInfo (eltsHpt, homeModInfoByteCode, homeModInfoObject)
import GHC.Unit.Home (isHomeUnit)
import GHC.Driver.Session
  (DynFlags, GeneralFlag(..), gopt, gopt_set, gopt_unset, targetProfile, needSourceNotes)
import GHC.Platform.Profile (Profile)
import GHC.IfaceToCore (typecheckIface)
import GHC.Stg.Pipeline (StgCgInfos, stg2stgWithExternalScope)
import GHC.Stg.Syntax (CgStgTopBinding, GenStgTopBinding(..), GenStgBinding(..))
import GHC.Tc.Utils.Monad (initIfaceCheck)
import GHC.Types.Var.Set (IdSet, elemVarSet, mkVarSet, unionVarSets)
import GHC.Types.Unique.Set (nonDetEltsUniqSet)
import GHC.Types.Unique (getKey)
import GHC.Types.Var (Id, isId, varName, varUnique)
import GHC.Types.Name (Name, isExternalName, nameModule_maybe, wiredInNameTyThing_maybe)
import GHC.Types.TyThing (TyThing(..))
import GHC.Types.Name.Env (plusNameEnv, emptyNameEnv, disjointNameEnv)
import GHC.Unit.Types (Module, moduleUnit, toUnitId)
import GHC.Unit.Module.Location
  ( ModLocation, pattern ModLocation
  , ml_hs_file, ml_hi_file, ml_dyn_hi_file, ml_obj_file, ml_dyn_obj_file, ml_hie_file )
import GHC.Unit.Module.ModIface (ModIface, mi_module)
import GHC.Unit.Module.Deps (dep_orphs, dep_finsts)
import GHC.Unit.Module.ModDetails (md_types, md_insts, md_fam_insts, md_rules)
import GHC.Unit.Module.ModGuts (CgGuts(..), ModGuts(..))
import GHC.Types.TypeEnv (typeEnvTyCons, typeEnvIds, typeEnvElts, lookupTypeEnv)
import GHC.Utils.Outputable (ppr, showSDocUnsafe, text)
import Tidepool.NameCacheIdentity (nameCacheIdentity)
import Tidepool.ExecutionSchema (SymbolIdentity)
import Tidepool.Identity (nameSymbolIdentity)
import Tidepool.EffectSchema (YieldSite)
import Tidepool.ArtifactBytes (ArtifactBytes, artifactDigestBytes)
import qualified Data.ByteString as BS
import Tidepool.PreparedSites
  ( PreparedSite, SiteRejection, IntrinsicCensus
  , censusPreparedIntrinsics, intrinsicFree, intrinsicNames
  , resolvePreparedSiblings, PreparedSiteEnvironment, PreparedSiteDependencies
  , resolvePreparedSiteEnvironment, acquirePreparedSitesWithDependencies, completePreparedSites )
import Tidepool.PreparedSites qualified as Sites
import Tidepool.TypeSyntaxIdentity (encodeTypeSyntaxIdentity)
import Tidepool.PreparedFacts (PreparedReferenceGroups, preparedReferenceGroups)
import Tidepool.PreparedStg.Internal
import Tidepool.FinalizedModule
  ( FinalizedModule, finalizedTidyGuts, finalizedHomeModInfo, finalizedInterfaceNameCache
  , FinalizedIdentity, finalizedIdentity, sameFinalizedInterfaceOwner )
import Tidepool.ConstructorIdentity (IdentityResolver, captureIdentityResolver)
import GHC.Unit.Home.ModInfo (hm_iface, hm_details)
import Tidepool.ExactScope (ExactScope)
import Tidepool.HomeProducts
  ( CanonicalOriginalInput, CanonicalOriginalInputs, lookupCanonicalOriginalInput, canonicalOriginalVersion, recoverCanonicalOriginalWithPrevious
  , LiveOriginal, liveOriginalVersion, liveFinalization
  , OriginalVersion, originalVersionOwner, originalVersionInRecoveryScope, AdmittedFinalizedOriginal
  , admittedOriginalModule, admittedOriginalLocation, admitOriginalRecoveryScope
  , recoverAdmittedFinalizedOriginalWithPrevious )
import Tidepool.Timing (readTimingEnabled, timePhase, timeModuleDetailPhase, emitCount
  , ReuseContext, TaskAttempt, TaskComponent(..), TaskOwner(..), timeTaskDetailPhase)
import Tidepool.TypePolicy (TypeGraph, emptyTypeGraph)
import Tidepool.FatIface
  ( ExactInterfaceFailure(..), readHomeInterface, readCapturedDefiningInterface
  , CoreOutline, CoreComponent, finalizedCoreOutline, coreComponentForName, allCoreComponents
  , FatOriginalVersion, fatOriginalOwner, fatOriginalFingerprints, fatComponentVersion
  , fatComponentOrdinals, fatComponentOrdinal, fatComponentBindings, fatComponentReservedSpellings
  , FatIfaceSelection, fatSelectionVersion, fatSelectionComponents
  , fatSelectionDemandedGroupCount, fatSelectionPreparedGroupCount
  , OwnerInterfaceContext, ownerInterfaceModIface, ownerInterfaceLocation, ownerInterfaceBytes, ownerInterfaceTyCons, ownerInterfaceEntries
  , sameOwnerInterfaceContext, ownerInterfaceMatchesOriginal, OwnerInterfaceCache, lookupOwnerInterface, cacheOwnerInterface
  , OwnerInterfaceSnapshot, lookupOwnerInterfaceSnapshot )
import Tidepool.FatIface.Internal qualified as Shared

-- | Observe prepared output without replacing its compiler-owned evidence.
pmIdentityResolver :: PreparedModule -> IdentityResolver
pmIdentityResolver = preparedIdentityResolver

pmModule :: PreparedModule -> Module
pmModule = preparedModule

pmCoverage :: PreparedModule -> PreparedCoverage
pmCoverage = preparedCoverage

pmHasOriginalRoster :: PreparedModule -> Bool
pmHasOriginalRoster prepared = case preparedRoster prepared of
  BindingView{} -> False
  _ -> True

pmBindings :: PreparedModule -> [(CgStgTopBinding, IdSet)]
pmBindings = preparedBindings

pmStableTopSpellings :: PreparedModule -> Map Name Text
pmStableTopSpellings = preparedStableTopSpellings

pmTagSigs :: PreparedModule -> StgCgInfos
pmTagSigs = preparedTagSigs

pmSitedSiblings :: PreparedModule -> Map String Id
pmSitedSiblings = preparedSitedSiblings

pmYieldSites :: PreparedModule -> [YieldSite]
pmYieldSites = preparedYieldSites

pmPreparedSites :: PreparedModule -> [PreparedSite]
pmPreparedSites = preparedPreparedSites

pmTypeGraph :: PreparedModule -> TypeGraph
pmTypeGraph = preparedTypeGraph

pmSiteRejections :: PreparedModule -> [SiteRejection]
pmSiteRejections = preparedSiteRejections

pmRequestSiteTyCon :: PreparedModule -> Maybe TyCon
pmRequestSiteTyCon = preparedRequestSiteTyCon

-- | Projection can select existing groups; it cannot introduce bodies or sites.
filterPreparedBindings :: ((CgStgTopBinding, IdSet) -> Bool) -> PreparedModule -> PreparedModule
filterPreparedBindings keep prepared =
  bindingView prepared (filter (keep . snd) (preparedBindingsWithOrdinals prepared))

emptyPreparedBindingView :: PreparedModule -> PreparedModule
emptyPreparedBindingView prepared = bindingView prepared []

bindingView :: PreparedModule -> [(Word32, (CgStgTopBinding, IdSet))] -> PreparedModule
bindingView prepared items = prepared
  { preparedRoster = BindingView (map fst items), preparedBindings = map snd items }

pmOriginalTopNames :: PreparedModule -> Set.Set Name
pmOriginalTopNames = preparedOriginalTopNames

-- HOME coordinates interleave the complete STG rosters of canonical units.
-- A component may float several new STG tops per original Core group.
-- The issuing task checks the last coordinate before releasing a body.
preparedBindingsWithOrdinals :: PreparedModule -> [(Word32, (CgStgTopBinding, IdSet))]
preparedBindingsWithOrdinals prepared = zip coordinates (pmBindings prepared)
  where
    coordinates = case preparedRoster prepared of
      BindingView indices -> indices
      CompleteHomeRoster indices -> indices
      OriginalRoster -> case pmCoverage prepared of
        HomeComponent (HomeCoordinates unit width) ->
          [fromIntegral (homeUnitSlot unit + i * width) | i <- [0..]]
        _ -> [0..]

-- | Each view retains its original position and typed-site facts.
preparedBindingGroups :: PreparedModule -> [(Word32, PreparedModule)]
preparedBindingGroups prepared =
  [ (ordinal, bindingView prepared [item])
  | item@(ordinal, _) <- preparedBindingsWithOrdinals prepared ]

-- | Intrinsics use original GHC Names, independently of their diagnostic text.
preparedRejectsIntrinsic :: PreparedModule -> Id -> Bool
preparedRejectsIntrinsic prepared identifier =
  varName identifier `Set.member` preparedIntrinsicNames prepared

-- | Expected entries come from the exact declaring interface. Local tops
-- introduced by CorePrep do not acquire declarations through their spelling.
preparedExpectedEntry :: PreparedModule -> Id -> Maybe Id
preparedExpectedEntry prepared = expectedEntry (preparedExpectedEntries prepared) . varName

expectedEntry :: PreparedEntryContext -> Name -> Maybe Id
expectedEntry entries name = case entries of
  ProvisionalEntries supplied -> Map.lookup name supplied
  DeclaringEntries context -> Map.lookup name (ownerInterfaceEntries context)
  HomeEntries original -> case lookupTypeEnv (md_types (hm_details (finalizedHomeModInfo original))) name of
    Just (AnId binder) | isExternalName name && varName binder == name -> Just binder
    _ -> Nothing

-- | The typed census, not an empty site list, determines authority dependence.
preparedUsesSiteAuthority :: PreparedModule -> Bool
preparedUsesSiteAuthority = preparedAuthorityDependent

-- | All prepared-body caches use the same evidence check. No proof, or a
-- failed authority lookup, cannot authorize a dependent prepared-product hit.
preparedSiteDependenciesMatch :: PreparedSiteEnvironment -> Map String Id -> PreparedModule -> Bool
preparedSiteDependenciesMatch environment siblings prepared =
  not (preparedAuthorityDependent prepared)
    || maybe False (Sites.preparedSiteDependenciesMatch environment siblings)
         (preparedSiteDependencies prepared)

-- | Alternatives retain the same completed Core independently of the authority
-- observations used during lowering. Only verifiable consumed facts deduplicate.
preparedSiteDependenciesEquivalent :: PreparedModule -> PreparedModule -> Bool
preparedSiteDependenciesEquivalent first second =
  case (preparedAuthorityDependent first, preparedAuthorityDependent second) of
    (False, False) -> True
    (True, True) -> case (preparedSiteDependencies first, preparedSiteDependencies second) of
      (Just facts, Just facts') -> Sites.preparedSiteDependenciesEquivalent facts facts'
      _ -> False
    _ -> False

-- Equal exact dependency observations must share an index bucket. The outer
-- Nothing is unverifiable; Just Nothing is authority-independent preparation.
type PreparedAlternativeKey = Maybe Sites.PreparedSiteDependencyKey

preparedAlternativeKey :: PreparedModule -> Maybe PreparedAlternativeKey
preparedAlternativeKey prepared
  | not (preparedAuthorityDependent prepared) = Just Nothing
  | otherwise = Just <$> (preparedSiteDependencies prepared >>= Sites.preparedSiteDependencyKey)

type PreparedVariants = Sites.OrderedAlternatives PreparedAlternativeKey PreparedModule

preparedVariant :: PreparedModule -> PreparedVariants
preparedVariant prepared = Sites.singletonOrderedAlternative (preparedAlternativeKey prepared) prepared

-- Standalone eager preparation also supplies an independent reference for
-- checks of the canonical partition, sites and entry contracts.
prepareModule :: HscEnv -> ModLocation -> Map String Id -> FinalizedModule -> IO PreparedModule
prepareModule env location siblings finalized =
  acquireDirectModule Nothing env location siblings finalized >>= runPreparedModuleTask

prepareModuleWithSiteEnvironment :: PreparedSiteEnvironment -> HscEnv -> ModLocation
  -> Map String Id -> FinalizedModule -> IO PreparedModule
prepareModuleWithSiteEnvironment environment env location siblings finalized =
  acquireDirectModule (Just environment) env location siblings finalized >>= runPreparedModuleTask

-- | Acquired under the selected compiler context. The task retains typed
-- lowering inputs. Its resolver stays lazy for modules needing no nominal
-- lookups. Running a task never consults or replaces the live Session.
data PreparedModuleTask = PreparedModuleTask IdentityResolver (IO PreparedModule)

runPreparedModuleTask :: PreparedModuleTask -> IO PreparedModule
runPreparedModuleTask (PreparedModuleTask _ action) = action

acquirePreparedModule :: HscEnv -> ModLocation -> Map String Id -> FinalizedModule
  -> IO PreparedModuleTask
acquirePreparedModule = acquireCompleteHome Nothing

acquirePreparedModuleWithSiteEnvironment :: PreparedSiteEnvironment -> HscEnv -> ModLocation
  -> Map String Id -> FinalizedModule -> IO PreparedModuleTask
acquirePreparedModuleWithSiteEnvironment = acquireCompleteHome . Just

-- Generated drivers and importable sources may have identical source and
-- dependency fingerprints. Their preparation contracts are still distinct.
data SourcePreparation = ReusableHome | GeneratedDriver deriving (Eq)

preparedSourcePreparation :: PreparedModule -> Maybe SourcePreparation
preparedSourcePreparation prepared = case (pmCoverage prepared,preparedRoster prepared) of
  (CompleteSourceModule,CompleteHomeRoster{}) -> Just ReusableHome
  (CompleteSourceModule,OriginalRoster) -> Just GeneratedDriver
  _ -> Nothing

acquireSourceModule :: SourcePreparation -> PreparedSiteEnvironment -> HscEnv -> ModLocation
  -> Map String Id -> FinalizedModule -> IO PreparedModuleTask
acquireSourceModule ReusableHome = acquirePreparedModuleWithSiteEnvironment
acquireSourceModule GeneratedDriver = acquireDirectModule . Just

acquireDirectModule :: Maybe PreparedSiteEnvironment -> HscEnv -> ModLocation
  -> Map String Id -> FinalizedModule -> IO PreparedModuleTask
acquireDirectModule environment env location siblings finalized =
  acquireCompleteBindings (Just (hm_iface (finalizedHomeModInfo finalized)))
    environment env location siblings (finalizedTidyGuts finalized)

-- A private expression cannot be imported. Keep GHC's tidied binding identities
-- and the same ordered instance closure mkPartialIface would copy from mg_deps.
-- There is no defining interface for the identity resolver, so no local type
-- or instance may escape. The aggregate instance environments include imports.
data PrivateDriver = PrivateDriver !CgGuts ![Module] ![Module]

privateDriverGuts :: PrivateDriver -> CgGuts
privateDriverGuts (PrivateDriver guts _ _) = guts

privateDriverInstanceOwners :: PrivateDriver -> ([Module], [Module])
privateDriverInstanceOwners (PrivateDriver _ orphans families) = (orphans, families)

tidyPrivateDriver :: Module -> HscEnv -> ModGuts -> IO PrivateDriver
tidyPrivateDriver owner env simplified = do
  let deps = mg_deps simplified
      orphans = dep_orphs deps
      families = dep_finsts deps
      valueOnly AnId{} = True
      valueOnly _ = False
      refuse = fail "private expression introduced module-level declarations"
  unless (mg_module simplified == owner && null (mg_tcs simplified)
      && null (mg_patsyns simplified) && null (mg_insts simplified)
      && null (mg_fam_insts simplified) && null (mg_rules simplified)
      && owner `notElem` orphans && owner `notElem` families) refuse
  (guts, details) <- hscTidy env simplified
  -- Simplification attaches local rules to their binders. Tidy recovers
  -- the rules that would actually be visible in the interface.
  unless (cg_module guts == owner && null (cg_tycons guts)
      && all valueOnly (typeEnvElts (md_types details))
      && null (instEnvElts (md_insts details)) && null (md_fam_insts details)
      && null (md_rules details)) refuse
  pure (PrivateDriver guts orphans families)

acquirePrivateDriver :: PreparedSiteEnvironment -> HscEnv -> ModLocation
  -> Map String Id -> PrivateDriver -> IO PreparedModuleTask
acquirePrivateDriver environment env location siblings (PrivateDriver guts _ _) =
  acquireCompleteBindings Nothing (Just environment) env location siblings guts

acquireCompleteBindings :: Maybe ModIface -> Maybe PreparedSiteEnvironment -> HscEnv
  -> ModLocation -> Map String Id -> CgGuts -> IO PreparedModuleTask
acquireCompleteBindings defining environment env location siblings guts =
  acquireTypedBindings (ProvisionalEntries Map.empty) IncludeConstructorWorkers
    defining environment DirectSource env (cg_module guts) location
    (cg_tycons guts) (resolvePreparedSiblings (cg_binds guts)) siblings (cg_binds guts)

-- | Exact optimized bindings retain their defining module and interface
-- context. No fabricated ModSummary or cross-module Core grouping is needed:
-- source and recovered inputs use the same preparation owner below.
data RecoveredModuleInput = RecoveredModuleInput
  { recoveredModule :: Module
  , recoveredLocation :: ModLocation
  , recoveredTyCons :: [TyCon]
  , recoveredBindings :: [CoreBind]
  , recoveredEntries :: Map Name Id
  }

-- | Failures while acquiring the defining-module context for an exact group.
-- A failed interface load is distinct from a missing binding: callers may
-- report or retry the former, but must never silently drop the group.
data RecoveredModuleFailure
  = RecoveredModuleFinderFailure Module String
  | RecoveredModuleInterfaceFailure Module String
  | RecoveredModulePreparationFailure Module String
  deriving (Eq)

instance Show RecoveredModuleFailure where
  show failure = case failure of
    RecoveredModuleFinderFailure owner reason ->
      "finder failure for " ++ renderModule owner ++ ": " ++ reason
    RecoveredModuleInterfaceFailure owner reason ->
      "interface failure for " ++ renderModule owner ++ ": " ++ reason
    RecoveredModulePreparationFailure owner reason ->
      "preparation failure for " ++ renderModule owner ++ ": " ++ reason
    where
      renderModule = showSDocUnsafe . ppr

prepareRecoveredModule :: HscEnv -> RecoveredModuleInput -> IO PreparedModule
prepareRecoveredModule hscEnv input =
  acquireRecoveredModule hscEnv input >>= runPreparedModuleTask

acquireRecoveredModule :: HscEnv -> RecoveredModuleInput -> IO PreparedModuleTask
acquireRecoveredModule = acquireRecoveredModuleUsingSiteEnvironment Nothing

acquireRecoveredModuleUsingSiteEnvironment :: Maybe PreparedSiteEnvironment
  -> HscEnv -> RecoveredModuleInput -> IO PreparedModuleTask
acquireRecoveredModuleUsingSiteEnvironment environment env input =
  acquireTypedBindings (ProvisionalEntries (recoveredEntries input)) IncludeConstructorWorkers
    Nothing environment RecoveredSubset env (recoveredModule input) (recoveredLocation input)
    (recoveredTyCons input) (resolvePreparedSiblings (recoveredBindings input)) Map.empty
    (recoveredBindings input)

-- Fat Core's local IdInfo is not the executable interface contract. Restore
-- only entry-relevant fields; occurrence analyses and unfoldings still belong
-- to the recovered body. Source arity counts Core arguments, not LF registers.
restoreRecoveredEntries :: PreparedEntryContext -> CoreBind -> IO CoreBind
restoreRecoveredEntries entries binding = case binding of
  NonRec binder body -> uncurry NonRec <$> restore (binder, body)
  Rec pairs -> Rec <$> mapM restore pairs
  where
    restore pair@(binder, body) = case expectedEntry entries (varName binder) of
      Nothing | HomeEntries original <- entries, isExternalName (varName binder) ->
        throwIO (AbsentHomeEntry (cg_module (finalizedTidyGuts original)) (varName binder))
      Nothing -> pure pair
      Just original -> do
        unless (eqType (idType binder) (idType original)) $
          ioError (userError ("recovered defining entry type mismatch: " ++ showSDocUnsafe (ppr binder)))
        let arity = case importedIdLFInfo original of
              LFThunk{} -> 0
              _ -> idArity original
            metadata = setIdCprSig (setIdDmdSig (setIdArity binder arity)
              (idDmdSig original)) (idCprSig original)
        pure (metadata, etaExpand arity body)

-- Canonical components own original groups; the defining constructor workers
-- are prepared once as a separate unit, rather than injected in every subset.
data ConstructorWorkerPolicy = IncludeConstructorWorkers | OmitConstructorWorkers
  deriving (Eq, Ord)

-- The authority census and CorePrep must see the same implicit definitions.
-- In particular an omitted sibling worker can mention a request carrier.
workerTyCons :: ConstructorWorkerPolicy -> [TyCon] -> [TyCon]
workerTyCons IncludeConstructorWorkers = filter isDataTyCon
workerTyCons OmitConstructorWorkers = const []

-- One immutable index for a finalized original, whether it came from the
-- frontend or retained Core. Only selecting a binding forces the private graph.
data HomePlan = HomePlan
  { homePlanOriginal :: !FinalizedModule
  , homePlanGroupCount :: !Int
  , homeCore :: CoreOutline FinalizedModule
  , homeWorkers :: Set.Set Name
  , homeSymbols :: Map SymbolIdentity [Name]
  , homeSiblings :: Map String Id
  }

homePlan :: FinalizedModule -> HomePlan
homePlan original = HomePlan original (length bindings) (finalizedCoreOutline original)
  workers symbols (resolvePreparedSiblings bindings)
  where
    guts = finalizedTidyGuts original
    bindings = cg_binds guts
    -- These are precisely the definitions CorePrep's mkDataConWorkers adds.
    workers = Set.fromList
      [varName (dataConWorkId constructor)
      | tycon <- workerTyCons IncludeConstructorWorkers (cg_tycons guts)
      , constructor <- tyConDataCons tycon]
    symbols = Map.fromListWith (++)
      [(identity,[name]) | name <- map varName (bindersOfBinds bindings) ++ Set.toList workers
        , isExternalName name, Just identity <- [nameSymbolIdentity "value" name]]

homePlanOwner :: HomePlan -> Module
homePlanOwner = cg_module . finalizedTidyGuts . homePlanOriginal

-- A caller cannot pair an arbitrary subset with a HOME component anchor.
data HomeUnit = HomeBindings !HomePlan !(CoreComponent FinalizedModule) | HomeWorkers !HomePlan

homeUnitFor :: HomePlan -> SymbolIdentity -> Maybe HomeUnit
homeUnitFor plan symbol = do
  [name] <- Map.lookup symbol (homeSymbols plan)
  homeUnitForName plan name

homeUnitForName :: HomePlan -> Name -> Maybe HomeUnit
homeUnitForName plan name
  | Set.member name (homeWorkers plan) = Just (HomeWorkers plan)
  | otherwise = HomeBindings plan <$> coreComponentForName (homeCore plan) name

homeConstructorWorkers :: HomePlan -> Maybe HomeUnit
homeConstructorWorkers plan
  | Set.null (homeWorkers plan) = Nothing
  | otherwise = Just (HomeWorkers plan)

homeUnitKey :: HomeUnit -> FatPreparationUnit
homeUnitKey (HomeBindings _ component) = OriginalComponent (fatComponentOrdinal component)
homeUnitKey (HomeWorkers _) = ConstructorWorkers

homeUnitGroupCount :: HomeUnit -> Int
homeUnitGroupCount (HomeBindings _ component) = IntMap.size (fatComponentBindings component)
homeUnitGroupCount (HomeWorkers _) = 0

homeUnitSlot :: FatPreparationUnit -> Word64
homeUnitSlot (OriginalComponent anchor) = fromIntegral anchor + 1
homeUnitSlot ConstructorWorkers = 0

pmHomeUnit :: PreparedModule -> Maybe FatPreparationUnit
pmHomeUnit prepared = case pmCoverage prepared of
  HomeComponent (HomeCoordinates unit _) -> Just unit
  _ -> Nothing

data HomeUnitFailure
  = HomeUnitOwnerMismatch !Module
  | AbsentHomeEntry !Module !Name
  | HomeGroupOrdinalOverflow !Module !FatPreparationUnit !Integer
  deriving (Eq)

instance Exception HomeUnitFailure

instance Show HomeUnitFailure where
  show failure = case failure of
    HomeUnitOwnerMismatch owner -> "incompatible HOME component issuer for " ++ showSDocUnsafe (ppr owner)
    AbsentHomeEntry owner name -> "missing declaring entry in " ++ showSDocUnsafe (ppr owner)
      ++ " for " ++ showSDocUnsafe (ppr name)
    HomeGroupOrdinalOverflow owner unit ordinal -> "HOME group ordinal for " ++ showSDocUnsafe (ppr owner)
      ++ " " ++ show unit ++ " exceeds " ++ show (maxBound :: Word32) ++ ": " ++ show ordinal

-- The extent determines only the typed admission and the resulting roster.
-- Both extents hand the same private components to CorePrep, including the
-- constructor workers as one separate unit.
data HomeExtent = EntireHome !HomePlan | OneUnit !HomeUnit

data BindingPreparation = DirectSource | RecoveredSubset | PrepareHome !HomeExtent

acquireHomeUnit :: PreparedSiteEnvironment -> HscEnv -> ModLocation -> Map String Id
  -> HomeUnit -> IO PreparedModuleTask
acquireHomeUnit sites env location imported =
  acquireHome (Just sites) env location imported . OneUnit

acquireCompleteHome :: Maybe PreparedSiteEnvironment -> HscEnv -> ModLocation -> Map String Id
  -> FinalizedModule -> IO PreparedModuleTask
acquireCompleteHome sites env location imported =
  acquireHome sites env location imported . EntireHome . homePlan

acquireHome :: Maybe PreparedSiteEnvironment -> HscEnv -> ModLocation -> Map String Id
  -> HomeExtent -> IO PreparedModuleTask
acquireHome sites env location imported extent = do
  let (plan,workers,bindings) = case extent of
        EntireHome home -> (home,IncludeConstructorWorkers,cg_binds (finalizedTidyGuts (homePlanOriginal home)))
        OneUnit (HomeWorkers home) -> (home,IncludeConstructorWorkers,[])
        OneUnit (HomeBindings home component) ->
          (home,OmitConstructorWorkers,IntMap.elems (fatComponentBindings component))
      original = homePlanOriginal plan
      guts = finalizedTidyGuts original
      owner = homePlanOwner plan
      defining = hm_iface (finalizedHomeModInfo original)
  unless (mi_module defining == owner
      && toUnitId (moduleUnit owner) `Set.member` hsc_all_home_unit_ids env
      && finalizedInterfaceNameCache original == nameCacheIdentity (hsc_NC env))
    (throwIO (HomeUnitOwnerMismatch owner))
  acquireTypedBindings (HomeEntries original) workers (Just defining) sites
    (PrepareHome extent) env owner location (cg_tycons guts) (homeSiblings plan) imported bindings

-- All sources elaborate while Core still retains its types. The declaring
-- interface supplies entry facts before lowering and in the final projection.
acquireTypedBindings :: PreparedEntryContext -> ConstructorWorkerPolicy
  -> Maybe ModIface -> Maybe PreparedSiteEnvironment -> BindingPreparation -> HscEnv -> Module -> ModLocation
  -> [TyCon] -> Map String Id -> Map String Id -> [CoreBind] -> IO PreparedModuleTask
acquireTypedBindings entries workers defining selected preparation env owner location tycons ownedSiblings imported input = do
  timing <- readTimingEnabled
  bindings <- case preparation of
    DirectSource -> pure input
    _ -> mapM (restoreRecoveredEntries entries) input
  let dataTyCons = workerTyCons workers tycons
      census = censusPreparedIntrinsics dataTyCons bindings
  acquired <- if intrinsicFree census then pure Nothing else do
    environment <- maybe (timePhase timing "prepared_site_authority" (resolvePreparedSiteEnvironment env))
      pure selected
    task <- timePhase timing "prepared_site_acquire"
      (acquirePreparedSitesWithDependencies environment owner ownedSiblings imported bindings)
    pure (Just (environment, task))
  -- Acquisition has demanded the complete selected typed graphs, including
  -- lazy package declarations. Freeze once before issuing any numeric site;
  -- executable projection retains precisely this same immutable resolver.
  emitCount timing (case preparation of
    PrepareHome OneUnit{} -> "identity_resolver_capture_home_component"
    RecoveredSubset | isHomeUnit (hsc_home_unit env) (moduleUnit owner) ->
      "identity_resolver_capture_recovered_home"
    RecoveredSubset -> "identity_resolver_capture_recovered_package"
    _ -> "identity_resolver_capture_source_module") 1
  resolver <- captureIdentityResolver env defining
  (rewritten, sites, preparedSites, graph, rejections, carrier, dependencies) <- case acquired of
    Nothing -> pure (bindings, [], [], emptyTypeGraph, [], Nothing, Nothing)
    Just (environment, task) -> do
      (bodies, yields, issued, types, failures, evidence) <- timePhase timing "prepared_sites"
        (completePreparedSites resolver task)
      carrier <- evaluate (Sites.preparedSiteRequestAuthority environment)
      pure (bodies, yields, issued, types, failures, carrier, Just evidence)
  acquireBindingsWithScope resolver timing entries env owner location dataTyCons
    rewritten preparation ownedSiblings sites preparedSites graph rejections carrier dependencies census

-- | An exact subset can reference other external tops in its defining module.
-- Admit only those free Ids to GHC's preparation scope; they remain dependency
-- edges for recovery, not supplied definitions. Complete source modules never
-- use this scope extension, so missing source definitions still fail lint.
recoveredSubsetScope :: Module -> [CoreBind] -> [Id]
recoveredSubsetScope owner bindings =
  filter (not . (`elemVarSet` supplied))
    (nonDetEltsUniqSet (unionVarSets
      [exprSomeFreeVars belongsToOwner rhs | binding <- bindings, rhs <- bodies binding]))
  where
    supplied = mkVarSet (bindersOfBinds bindings)
    belongsToOwner identifier = isId identifier
      && isExternalName (varName identifier)
      && nameModule_maybe (varName identifier) == Just owner
    bodies (NonRec _ rhs) = [rhs]
    bodies (Rec pairs) = map snd pairs

-- | Exact versions and consumed site facts authorize completed-body reuse.
-- Canonical pure units are coalesced separately from typed exact-body variants.
-- The compiler universe supplies its fixed empty-HOME boot environment.
-- Its identity distinguishes independent package preparation owners.
data PackagePreparationContext = PackagePreparationContext Unique HscEnv

data PackagePreparationFailure = PackagePreparationContainsHome | PackagePreparationNameCacheMismatch
  deriving (Show)
instance Exception PackagePreparationFailure

newPackagePreparationContext :: HscEnv -> IO PackagePreparationContext
newPackagePreparationContext environment = do
  unless (null (eltsHpt (hsc_HPT environment)))
    (throwIO PackagePreparationContainsHome)
  PackagePreparationContext <$> newUnique <*> pure environment

packagePreparationEnvironment :: PackagePreparationContext -> HscEnv
packagePreparationEnvironment (PackagePreparationContext _ environment) = environment

samePackagePreparationContext :: PackagePreparationContext -> PackagePreparationContext -> Bool
samePackagePreparationContext (PackagePreparationContext first _) (PackagePreparationContext second _) = first == second

data CompletedFatComponent = CompletedFatComponent (Maybe Unique) PreparedUnit !(Map Word32 PackageGroupDonor)

completedFatUnit :: CompletedFatComponent -> PreparedUnit
completedFatUnit (CompletedFatComponent _ unit _) = unit

data PreparedBodyCache = PreparedBodyCache
  { cachedExactBodies :: MVar (Map Module (Map PreparedBodyKey PreparedVariants))
  , cachedOriginalModules :: MVar (Map Module (Map OriginalVersion PreparedOriginalAlternatives))
  , cachedHomeUnits :: !(MVar HomePreparations)
  , cachedFatComponents :: MVar (Map Module (Shared.LoadCache PreparedUnitKey CompletedFatComponent))
  }

-- Immutable owner slices cannot retain mutable nested component caches.
data PreparedBodySnapshot = PreparedBodySnapshot
  !(Map Module (Map PreparedBodyKey PreparedVariants))
  !(Map Module (Map OriginalVersion PreparedOriginalAlternatives))
  !HomePreparations
  !(Map Module (Shared.CompletedLoads PreparedUnitKey CompletedFatComponent))

-- A concurrently prepared component may carry a different declaring knot
-- for the same package. Keep only buckets from the selected issuer. Exact
-- canonical bodies carry their own OriginalVersion and site observations.
mergePreparedBodySnapshots :: OwnerInterfaceSnapshot -> OwnerInterfaceSnapshot
  -> PreparedBodySnapshot -> PreparedBodySnapshot -> PreparedBodySnapshot
mergePreparedBodySnapshots retained incoming (PreparedBodySnapshot exact originals local units)
    (PreparedBodySnapshot moreExact moreOriginals added moreUnits) =
  PreparedBodySnapshot
    (Map.unionWith (Map.unionWith mergePreparedVariants) exact (compatible moreExact))
    (Map.unionWith (Map.unionWith mergeOriginalAlternatives) originals moreOriginals)
    (Map.unionWith (Map.unionWith mergeHomePreparation) local added)
    (Map.unionWith (Shared.mergeCompletedLoads mergeFatComponent) units (compatible moreUnits))
  where
    compatible :: Map Module a -> Map Module a
    compatible rows = Map.filterWithKey (\owner _ -> case lookupOwnerInterfaceSnapshot retained owner of
      Nothing -> True
      Just issued -> maybe False (sameOwnerInterfaceContext issued) (lookupOwnerInterfaceSnapshot incoming owner)) rows

-- Raw projection evidence is tied to a particular prepared allocation. A
-- second cold lane may independently produce an equivalent alternative.
preparedOriginalAllocations :: PreparedBodySnapshot -> Module -> [StableName PreparedModule]
preparedOriginalAllocations (PreparedBodySnapshot _ originals selected _) owner =
  [token | versions <- maybe [] pure (Map.lookup owner originals)
    , alternatives <- Map.elems versions
    , PreparedOriginalAlternative _ _ token <- Sites.orderedAlternatives alternatives]
  ++ [token | versions <- maybe [] pure (Map.lookup owner selected)
    , HomePreparation _ units <- Map.elems versions, alternatives <- Map.elems units
    , PreparedOriginalAlternative _ _ token <- Sites.orderedAlternatives alternatives]

freezePreparedBodyCache :: PreparedBodyCache -> IO PreparedBodySnapshot
freezePreparedBodyCache cache = PreparedBodySnapshot
  <$> readMVar (cachedExactBodies cache)
  <*> readMVar (cachedOriginalModules cache)
  <*> readMVar (cachedHomeUnits cache)
  <*> (readMVar (cachedFatComponents cache) >>= traverse Shared.freezeLoadCache)

thawPreparedBodyCache :: PreparedBodySnapshot -> IO PreparedBodyCache
thawPreparedBodyCache (PreparedBodySnapshot exact originals homes components) = PreparedBodyCache
  <$> newMVar exact <*> newMVar originals <*> newMVar homes
  <*> (traverse Shared.thawLoadCache components >>= newMVar)

restrictPreparedBodySnapshot :: Set.Set Module -> PreparedBodySnapshot -> PreparedBodySnapshot
restrictPreparedBodySnapshot owners (PreparedBodySnapshot exact originals homes components) =
  PreparedBodySnapshot (Map.restrictKeys exact owners) (Map.restrictKeys originals owners)
    (Map.restrictKeys homes owners) (Map.restrictKeys components owners)

-- A canonical root owns only this version. In particular, it must never
-- keep a lineage of per-compilation LiveHome keys alive across fresh decodes.
certifiedBodySnapshot :: BS.ByteString -> OriginalVersion -> PreparedBodySnapshot -> Maybe PreparedBodySnapshot
certifiedBodySnapshot domain version (PreparedBodySnapshot _ originals homes _) =
  let whole = one (\rows -> Map.restrictKeys rows (Set.singleton version)) originals
      selected = one (Map.filterWithKey (\(HomeKey origin _) _ ->
        origin == CertifiedHome (Just domain) version)) homes
  in if Map.null whole && Map.null selected then Nothing
      else Just (PreparedBodySnapshot Map.empty whole selected Map.empty)
  where
    owner = originalVersionOwner version
    one :: (Map k v -> Map k v) -> Map Module (Map k v) -> Map Module (Map k v)
    one select rows = case select <$> Map.lookup owner rows of
      Just entries | not (Map.null entries) -> Map.singleton owner entries
      _ -> Map.empty

-- Package retention is admitted against the actual defining-context issuer.
-- Context-sensitive exact bodies and HOME original projections stay local.
packagePreparedBodySnapshot :: PackagePreparationContext -> OwnerInterfaceSnapshot
  -> PreparedBodySnapshot -> PreparedBodySnapshot
packagePreparedBodySnapshot (PackagePreparationContext universe environment) owners
    (PreparedBodySnapshot _ _ _ components) =
  PreparedBodySnapshot Map.empty Map.empty Map.empty (Map.mapWithKey select
    (Map.filterWithKey (\owner _ -> not (isHomeUnit (hsc_home_unit environment) (moduleUnit owner))) components))
  where
    select owner = Shared.selectCompletedLoads
      (purePackageUnit universe (lookupOwnerInterfaceSnapshot owners owner))

purePackageUnit :: Unique -> Maybe OwnerInterfaceContext -> PreparedUnitKey -> CompletedFatComponent -> Bool
purePackageUnit universe owner (PreparedUnitKey (PreparedUnitOrigin version _) issuer) (CompletedFatComponent origin unit _) =
  origin == Just universe && not (preparedUsesSiteAuthority (preparedUnitModule unit))
    && case owner of
      Just context -> Shared.ownerInterfaceIdentity context == issuer
        && ownerInterfaceMatchesOriginal context version
      Nothing -> False

-- A relation cannot outlive its package checkpoint's exact cache entries.
-- Merging a concurrent publication or evicting an owner may withdraw one.
packageComponentsCurrent :: PackagePreparationContext -> OwnerInterfaceCache -> PreparedBodyCache
  -> [PreparedComponents] -> IO Bool
packageComponentsCurrent basis owners cache selected = do
  disabled <- bodyReuseDisabled
  buckets <- readMVar (cachedFatComponents cache)
  if disabled then pure False else fmap and $ forM selected $ \components -> do
    let owner = fatOriginalOwner (preparedComponentVersion components)
    context <- lookupOwnerInterface owners owner
    case Map.lookup owner buckets of
      Just bucket -> do
        completed <- Shared.readCompletedLookup bucket
        pure $! componentsSelected basis context completed components
      Nothing -> pure False

packageComponentsSelected :: PackagePreparationContext -> OwnerInterfaceSnapshot -> PreparedBodySnapshot
  -> PreparedComponents -> Bool
packageComponentsSelected basis owners (PreparedBodySnapshot _ _ _ buckets) components =
  case Map.lookup owner buckets of
    Nothing -> False
    Just bucket -> componentsSelected basis (lookupOwnerInterfaceSnapshot owners owner)
      (Shared.lookupCompletedLoad bucket) components
  where owner = fatOriginalOwner (preparedComponentVersion components)

componentsSelected :: PackagePreparationContext -> Maybe OwnerInterfaceContext
  -> (PreparedUnitKey -> Maybe CompletedFatComponent) -> PreparedComponents -> Bool
componentsSelected (PackagePreparationContext universe environment) context completed components =
  not (isHomeUnit (hsc_home_unit environment) (moduleUnit owner))
    && maybe False (sameOwnerInterfaceContext (componentsContext components)) context
    && all selected (preparedComponentUnits components)
  where
    owner = fatOriginalOwner (preparedComponentVersion components)
    selected unit =
      let key = preparedUnitKey unit
      in case completed key of
        Just live -> purePackageUnit universe context key live && samePreparedUnit unit (completedFatUnit live)
        Nothing -> False

-- Defining-context wrappers retain their exact binder census. Canonical fat
-- selections additionally seal the original body version. Every key retains
-- its defining-context issuer, so equal interface bytes cannot mix contexts.
data PreparedBodyKey
  = ContextBodyKey ConstructorWorkerPolicy Unique [[Word64]]
  | FatBodyKey ConstructorWorkerPolicy Unique FatOriginalVersion [[Word64]]
  deriving (Eq, Ord)

newPreparedBodyCache :: IO PreparedBodyCache
newPreparedBodyCache = PreparedBodyCache <$> newMVar Map.empty <*> newMVar Map.empty
  <*> newMVar Map.empty <*> newMVar Map.empty

-- A request borrows immutable body alternatives for one exact demanded owner.
-- The destination's mutable buckets remain private to the current completion.
inheritPreparedBodyOwner :: PreparedBodyCache -> PreparedBodySnapshot -> Module -> IO ()
inheritPreparedBodyOwner target (PreparedBodySnapshot exact originals homes _) owner = do
  forM_ (Map.lookup owner exact) $ \entries -> modifyMVar_ (cachedExactBodies target) $ \current -> pure
    (Map.insertWith (Map.unionWith mergePreparedVariants) owner entries current)
  forM_ (Map.lookup owner originals) $ \entries -> modifyMVar_ (cachedOriginalModules target) $ \current -> pure
    (Map.insertWith (Map.unionWith mergeOriginalAlternatives) owner entries current)
  forM_ (Map.lookup owner homes) $ \entries -> modifyMVar_ (cachedHomeUnits target) $ \current -> pure
    (Map.insertWith (Map.unionWith (flip mergeHomePreparation)) owner entries current)

-- Issued by the same acquisition that checks the current canonical proof.
-- Imported siblings must be those actually available at this demand.
data OriginalReceiver = OriginalReceiver HscEnv PreparedSiteEnvironment (Map String Id)

-- Only a verified transfer can associate a donor projection with a fresh
-- prepared allocation. Stable names have no authority outside this pairing.
data ReboundOriginal = ReboundOriginal !(StableName PreparedModule) !PreparedModule

reboundOriginalBodies :: ReboundOriginal -> (StableName PreparedModule,PreparedModule)
reboundOriginalBodies (ReboundOriginal source current) = (source,current)

-- Only a rejected donor can justify trying another. An already selected
-- body must keep its own projection identity, even when it has no groups.
data OriginalInheritance a
  = OriginalUnavailable
  | OriginalAlreadyPresent
  | OriginalInherited !ReboundOriginal a

-- Verify offers in order. Return the matching donor's projection evidence
-- only with the allocation it actually supplied.
inheritOriginalVersion :: OriginalReceiver -> PreparedBodyCache -> OriginalVersion
  -> [IO (PreparedBodySnapshot,a)] -> IO (OriginalInheritance a)
inheritOriginalVersion (OriginalReceiver env sites siblings) target version = tryDonors
  where
    owner = originalVersionOwner version
    tryDonors [] = pure OriginalUnavailable
    tryDonors (offer:rest) = do
      (PreparedBodySnapshot _ originals _ _,evidence) <- offer
      result <- case lookupOwnerEntry owner version originals of
        Nothing -> pure OriginalUnavailable
        Just alternatives -> tryBodies evidence (Sites.orderedAlternatives alternatives)
      case result of
        OriginalUnavailable -> do
          timing <- readTimingEnabled
          emitCount timing "world.cell.sibling_body_skips" 1
          tryDonors rest
        _ -> pure result
    tryBodies _ [] = pure OriginalUnavailable
    tryBodies evidence (PreparedOriginalAlternative original prepared token:rest) = do
      rebound <- rebindOriginal sites siblings
        (captureIdentityResolver env (Just (hm_iface (finalizedHomeModInfo original)))) prepared
      case rebound of
        Nothing -> tryBodies evidence rest
        Just current -> do
          allocation <- makeStableName current
          let alternative = PreparedOriginalAlternative original current allocation
          -- Never publish a projection key for an allocation that an
          -- equivalent, already admitted receiver body would displace.
          modifyMVar (cachedOriginalModules target) $ \known ->
            let available = maybe [] Sites.orderedAlternatives (lookupOwnerEntry owner version known)
                matches (PreparedOriginalAlternative _ body _) =
                  preparedSiteDependenciesMatch sites siblings body
            in if any matches available then pure (known,OriginalAlreadyPresent)
               else pure (insertOriginalAlternative owner version alternative known,
                          OriginalInherited (ReboundOriginal token current) evidence)

-- A completed sibling and an overlapping task have the same obligations.
-- Numeric sites depend on exact syntax as well as typed helper observations.
-- The receiver supplies both its resolver and its carrier.
rebindOriginal :: PreparedSiteEnvironment -> Map String Id -> IO IdentityResolver
  -> PreparedModule -> IO (Maybe PreparedModule)
rebindOriginal sites siblings resolve prepared
  | not (preparedSiteDependenciesMatch sites siblings prepared) = pure Nothing
  | otherwise = do
      resolver <- resolve
      if not (all (sameSyntax resolver) (pmPreparedSites prepared)) then pure Nothing else do
        carrier <- evaluate $ if preparedUsesSiteAuthority prepared
          then Sites.preparedSiteRequestAuthority sites else Nothing
        Just <$> evaluate prepared {preparedIdentityResolver=resolver,preparedRequestSiteTyCon=carrier}
  where
    graph = pmTypeGraph prepared
    sameSyntax resolver site =
      let roots = Sites.psWireNode site : Sites.psInputNodes site
      in case encodeTypeSyntaxIdentity (pmIdentityResolver prepared) graph roots of
        Left _ -> False
        Right prior -> case encodeTypeSyntaxIdentity resolver graph roots of
          Right actual -> prior == actual
          Left _ -> False

-- Only running, independently admitted canonical tasks may share lowering.
-- Claim the work in the executor, never while building a task list. No caller
-- can wait for an unsubmitted task. Keep no completed entries here.
data OriginalPart = FullOriginal !OriginalVersion | SelectedHome !HomeKey !FatPreparationUnit
  deriving (Eq, Ord)

data ActiveOriginals policy = ActiveOriginals
  !(MVar (Map (policy,OriginalPart) (Shared.Entry PreparedModule)))

newActiveOriginals :: IO (ActiveOriginals policy)
newActiveOriginals = ActiveOriginals <$> newMVar Map.empty

data OriginalLowering
  = IndependentOriginal
  | SharedOriginal !(OriginalPart -> IO PreparedModule -> IO (Bool,PreparedModule))

shareOriginalLowering :: Ord policy => ActiveOriginals policy -> policy -> OriginalLowering
shareOriginalLowering (ActiveOriginals active) policy = SharedOriginal $ \version ->
  Shared.lookupSharedLoad active id const (\_ _ -> False) (policy,version)

lowerOriginal :: OriginalLowering -> OriginalPart -> PreparedSiteEnvironment
  -> Map String Id -> PreparedModuleTask -> IO PreparedModule
lowerOriginal IndependentOriginal _ _ _ task = runPreparedModuleTask task
lowerOriginal (SharedOriginal share) version sites siblings (PreparedModuleTask resolver run) = do
  timing <- readTimingEnabled
  let lower = emitCount timing "world.cell.canonical_lowerings" 1 >> run
  (joined,prepared) <- share version lower
  if not joined then pure prepared else do
    rebound <- rebindOriginal sites siblings (pure resolver) prepared
    case rebound of
      Just current -> emitCount timing "world.cell.concurrent_canonical_bodies" 1 >> pure current
      Nothing -> emitCount timing "world.cell.concurrent_canonical_mismatches" 1 >> lower

-- The first source chooses the unit. Other checkpoints can contribute
-- ordinals only for that very same preparation.
mergeFatComponent :: CompletedFatComponent -> CompletedFatComponent -> CompletedFatComponent
mergeFatComponent first@(CompletedFatComponent origin unit known) (CompletedFatComponent other next additions)
  | origin == other && samePreparedUnit unit next =
      CompletedFatComponent origin unit (Map.union known additions)
  | otherwise = first

lookupOwnerEntry :: Ord key => Module -> key -> Map Module (Map key value) -> Maybe value
lookupOwnerEntry owner key entries = Map.lookup owner entries >>= Map.lookup key

mergePreparedVariants :: PreparedVariants -> PreparedVariants -> PreparedVariants
mergePreparedVariants earlier later = fst
  (Sites.mergeOrderedAlternatives preparedSiteDependenciesEquivalent earlier later)

evictPreparedBodyMatching :: PreparedBodyCache -> (Module -> Bool) -> IO ()
evictPreparedBodyMatching cache stale = do
  modifyMVar_ (cachedExactBodies cache) (pure . Map.filterWithKey (\owner _ -> not (stale owner)))
  modifyMVar_ (cachedOriginalModules cache)
    (pure . Map.filterWithKey (\owner _ -> not (stale owner)))
  modifyMVar_ (cachedHomeUnits cache)
    (pure . Map.filterWithKey (\owner _ -> not (stale owner)))
  modifyMVar_ (cachedFatComponents cache)
    (pure . Map.filterWithKey (\owner _ -> not (stale owner)))

-- A disabled observation is issued only after the normal version and site
-- witness lookup found an eligible product. It never describes a cold miss.
data PreparedBodyReuse = PreparedBodyReused | PreparedBodyMiss | PreparedBodyDisabled
  deriving (Eq, Show)

bodyReuseDisabled :: IO Bool
bodyReuseDisabled = (== Just "1") <$> lookupEnv "TIDEPOOL_DISABLE_BODY_REUSE"

-- Retained acceleration carries decoded bodies, never a consuming request's
-- admission proof. Every reoffer acquires its authority from the current scope.
data PreparedOriginalAlternative = PreparedOriginalAlternative !FinalizedModule PreparedModule !(StableName PreparedModule)

-- Preserve each reusable site view of one canonical body, in completion order.
-- Unverifiable preparation can retain decoded Core, but has no reusable site
-- view; keep at most one such fallback until a proven view is available.
type PreparedOriginalAlternatives = Sites.OrderedAlternatives PreparedAlternativeKey PreparedOriginalAlternative

originalAlternativeKey :: PreparedOriginalAlternative -> Maybe PreparedAlternativeKey
originalAlternativeKey (PreparedOriginalAlternative _ prepared _) = preparedAlternativeKey prepared

originalAlternative :: PreparedOriginalAlternative -> PreparedOriginalAlternatives
originalAlternative value = Sites.singletonOrderedAlternative (originalAlternativeKey value) value

mergeOriginalAlternatives :: PreparedOriginalAlternatives -> PreparedOriginalAlternatives
  -> PreparedOriginalAlternatives
mergeOriginalAlternatives earlier later = appendOriginals earlier (Sites.orderedAlternatives later)

appendOriginals :: PreparedOriginalAlternatives -> [PreparedOriginalAlternative] -> PreparedOriginalAlternatives
appendOriginals = foldl' add
  where
    reusable (PreparedOriginalAlternative _ prepared _) = preparedSiteDependenciesEquivalent prepared prepared
    equivalent (PreparedOriginalAlternative _ incoming _) (PreparedOriginalAlternative _ old _) =
      preparedSiteDependenciesEquivalent old incoming
    add known candidate = fst (Sites.insertPreferredAlternative equivalent (reusable candidate)
      (originalAlternativeKey candidate) candidate known)

insertOriginalAlternative :: Module -> OriginalVersion -> PreparedOriginalAlternative
  -> Map Module (Map OriginalVersion PreparedOriginalAlternatives)
  -> Map Module (Map OriginalVersion PreparedOriginalAlternatives)
insertOriginalAlternative owner version alternative =
  Map.insertWith (Map.unionWith (flip mergeOriginalAlternatives)) owner
    (Map.singleton version (originalAlternative alternative))

-- Full products and selected components have different rosters and durable
-- coordinates. Their prepared bodies can never substitute for one another.
data HomeOrigin
  = LiveHome !FinalizedIdentity
  | CertifiedHome !(Maybe BS.ByteString) !OriginalVersion
  deriving (Eq, Ord)

data HomeKey = HomeKey !HomeOrigin !HomeProfile deriving (Eq, Ord)
data HomeProfile = HomeProfile !Profile !IntSet.IntSet deriving (Eq, Ord)

-- These are the variable inputs to GHC's CorePrep, CoreToStg and STG
-- pipeline configurations under preparationFlags. A debug path or interactive
-- scope would add inputs that are not owned by this immutable original.
homeProfile :: HscEnv -> Maybe HomeProfile
homeProfile env
  | needSourceNotes flags || not (null (interactiveInScope (hsc_IC env))) = Nothing
  | otherwise = Just $! HomeProfile (targetProfile flags) enabled
  where
    flags = preparationFlags (hsc_dflags env)
    enabled = IntSet.fromList [fromEnum flag | flag <-
      [ Opt_CatchNonexhaustiveCases, Opt_DoCleverArgEtaExpansion, Opt_PedanticBottoms
      , Opt_DictsCheap, Opt_SpecEval, Opt_SpecEvalDictFun, Opt_AutoSccsOnIndividualCafs
      , Opt_InfoTableMap, Opt_ExternalDynamicRefs, Opt_DistinctConstructorTables, Opt_StgStats ]
      , gopt flag flags]

type HomePreparations = Map Module (Map HomeKey HomePreparation)
data HomePreparation = HomePreparation !HomePlan !(Map FatPreparationUnit PreparedOriginalAlternatives)

mergeHomePreparation :: HomePreparation -> HomePreparation -> HomePreparation
mergeHomePreparation (HomePreparation first previous) (HomePreparation _ incoming) =
  HomePreparation first (Map.unionWith preferLocal previous incoming)
  where
    -- Independent decodes of one certified version can contribute disjoint
    -- components. Once a component has been rebound to the retained plan,
    -- prefer its local allocation and projection over the donor on later
    -- commits. Preserve completion order among equivalent local views.
    local (PreparedOriginalAlternative issued _ _) =
      sameFinalizedInterfaceOwner (homePlanOriginal first) issued
    preferLocal earlier later
      | all local prior = mergeOriginalAlternatives earlier later
      | otherwise = let (here,foreignViews) = partition local (prior ++ Sites.orderedAlternatives later)
                    in appendOriginals Sites.emptyOrderedAlternatives (here ++ foreignViews)
      where prior = Sites.orderedAlternatives earlier

-- Live units obtain a portable original identity only from the writer that
-- matched this exact finalization. Keep the same allocation for source hits.
certifyHomePreparation :: PreparedBodyCache -> BS.ByteString -> LiveOriginal -> IO ()
certifyHomePreparation cache domain live = modifyMVar_ (cachedHomeUnits cache) $ \known -> do
  let version = liveOriginalVersion live
      original = liveFinalization live
      owner = originalVersionOwner version
      entries = Map.findWithDefault Map.empty owner known
      (fresh,other) = Map.partitionWithKey (\(HomeKey origin _) _ ->
        origin == LiveHome (finalizedIdentity original)) entries
      certified = CertifiedHome (Just domain) version
      additions = Map.mapKeysMonotonic (\(HomeKey _ profile) -> HomeKey certified profile) fresh
  if Map.null additions then pure known
    else pure (Map.insert owner (Map.unionWith mergeHomePreparation other additions) known)

-- The issuing workspace supplies already committed alternatives. No donor
-- callbacks or mutable loader state travel into a completed snapshot.
data HomeSharing
  = PrivateHomes
  | SharedHomes !BS.ByteString !OriginalLowering
      !(OriginalVersion -> IO ()) !(OriginalVersion -> IO [HomeOffer])

data HomeOffer = HomeOffer !PreparedBodySnapshot !(ReboundOriginal -> IO ())

homeDomain :: HomeSharing -> Maybe BS.ByteString
homeDomain PrivateHomes = Nothing
homeDomain (SharedHomes domain _ _ _) = Just domain

homeLowering :: HomeSharing -> OriginalLowering
homeLowering PrivateHomes = IndependentOriginal
homeLowering (SharedHomes _ strategy _ _) = strategy

-- Two acquisitions of one original may have independent GHC allocations.
-- After sharing STG, the receiver still supplies the declaring entry facts.
attachHomeEntries :: FinalizedModule -> PreparedModule -> IO PreparedModule
attachHomeEntries original prepared = case preparedExpectedEntries prepared of
  HomeEntries previous
    | sameFinalizedInterfaceOwner original previous -> pure prepared
    | otherwise -> evaluate prepared {preparedExpectedEntries=HomeEntries original}
  _ -> throwIO (HomeUnitOwnerMismatch (pmModule prepared))

data HomeSupport = HomeSupport !HomePlan !(HomeUnit -> IO (PreparedBodyReuse, PreparedModuleTask))

supportPlan :: HomeSupport -> HomePlan
supportPlan (HomeSupport plan _) = plan

data HomeWork = HomeWork !FatPreparationUnit !Int !(IO (PreparedBodyReuse, PreparedModuleTask))

homeWorkFor :: HomeSupport -> SymbolIdentity -> Maybe HomeWork
homeWorkFor (HomeSupport plan acquire) symbol = do
  unit <- homeUnitFor plan symbol
  pure (HomeWork (homeUnitKey unit) (homeUnitGroupCount unit) (acquire unit))

type HomeAcquirer = Map String Id -> Module -> IO (Maybe (AdmittedFinalizedOriginal, HomeSupport))

type OriginalRecovery = Module -> Maybe (OriginalVersion,FinalizedModule)
  -> IO (Maybe (OriginalVersion,AdmittedFinalizedOriginal))

newPreparedExactHome :: HscEnv -> PreparedBodyCache -> HomeSharing -> ExactScope -> IO HomeAcquirer
newPreparedExactHome env cache sharing scope = do
  admitted <- admitOriginalRecoveryScope env scope
  newPreparedHome env cache sharing (originalVersionInRecoveryScope admitted)
    (recoverAdmittedFinalizedOriginalWithPrevious admitted)

newPreparedCanonicalHome :: HscEnv -> PreparedBodyCache -> HomeSharing
  -> (Module -> Maybe CanonicalOriginalInput) -> IO HomeAcquirer
newPreparedCanonicalHome env cache sharing inputs =
  newPreparedHome env cache sharing (\owner -> inputs owner >>= canonicalOriginalVersion)
    (recoverCanonical env inputs)

recoverCanonical :: HscEnv -> (Module -> Maybe CanonicalOriginalInput) -> OriginalRecovery
recoverCanonical env inputs owner previous = case inputs owner of
  Nothing -> pure Nothing
  Just input -> recoverCanonicalOriginalWithPrevious env input previous

-- Admission authenticates the current inputs even if we can borrow the
-- immutable outline and every demanded prepared unit. Search siblings only
-- after a local miss, then retain their offers just for this acquisition.
newPreparedHome :: HscEnv -> PreparedBodyCache -> HomeSharing
  -> (Module -> Maybe OriginalVersion) -> OriginalRecovery -> IO HomeAcquirer
newPreparedHome env cache sharing versionFor recover = do
  sites <- resolvePreparedSiteEnvironment env
  let profile = homeProfile env
  pure $ \siblings owner -> case versionFor owner of
    Nothing -> pure Nothing
    Just version -> do
      let key = HomeKey (CertifiedHome (homeDomain sharing) version) <$> profile
      HomeViews local offers <- homeViews env cache sharing owner key
      previous <- case local of
        Just (HomePreparation plan _) | homeCompatible env (homePlanOriginal plan) -> pure (Just plan)
        _ -> fmap (listToMaybe . map (\(HomePreparation plan _,_) -> plan)) offers
      acquired <- recover owner (fmap (\plan -> (version,homePlanOriginal plan)) previous)
      forM acquired $ \(issued,admitted) -> do
        unless (issued == version) (throwIO (HomeUnitOwnerMismatch owner))
        let original = admittedOriginalModule admitted
            plan = case previous of
              Just known | sameFinalizedInterfaceOwner original (homePlanOriginal known) -> known
              _ -> homePlan original
        support <- prepareHomeSupport sites env (admittedOriginalLocation admitted) siblings
          cache sharing plan key local offers
        pure (admitted,support)

homeCompatible :: HscEnv -> FinalizedModule -> Bool
homeCompatible env original = finalizedInterfaceNameCache original == nameCacheIdentity (hsc_NC env)
  && not (isJust (homeModInfoByteCode home) || isJust (homeModInfoObject home))
  where home = finalizedHomeModInfo original

data HomeSource = FreshSource !FinalizedModule | PublishedSource !LiveOriginal

-- A captured source always keeps its actual compiler owner. Once the writer
-- has tied that owner to a canonical version it can also use units prepared
-- by earlier stages, sibling Worlds and exact previews.
prepareSourceHome :: PreparedSiteEnvironment -> HscEnv -> ModLocation -> Map String Id
  -> PreparedBodyCache -> HomeSharing -> HomeSource -> IO HomeSupport
prepareSourceHome sites env location siblings cache sharing source = do
  let (origin,original) = case source of
        FreshSource fresh -> (LiveHome (finalizedIdentity fresh),fresh)
        PublishedSource published ->
          (CertifiedHome (homeDomain sharing) (liveOriginalVersion published),liveFinalization published)
      owner = cg_module (finalizedTidyGuts original)
      key = HomeKey origin <$> homeProfile env
  HomeViews local offers <- homeViews env cache sharing owner key
  let plan = case local of
        Just (HomePreparation known _)
          | sameFinalizedInterfaceOwner original (homePlanOriginal known) -> known
        _ -> homePlan original
  prepareHomeSupport sites env location siblings cache sharing plan key local offers

data HomeViews = HomeViews !(Maybe HomePreparation) (IO [(HomePreparation,ReboundOriginal -> IO ())])

-- Only a certified key can consult other sources. Freeze the matching
-- offers on the first miss, shared by every component of this acquisition.
homeViews :: HscEnv -> PreparedBodyCache -> HomeSharing -> Module -> Maybe HomeKey -> IO HomeViews
homeViews env cache sharing owner key = do
  search <- case (sharing,key) of
    (SharedHomes _ _ inherit find,Just (HomeKey (CertifiedHome _ version) _)) -> do
      inherit version
      offered <- newIORef Nothing
      pure $ readIORef offered >>= \case
        Just candidates -> pure candidates
        Nothing -> do
          donors <- find version
          let candidates = [(units,accepted)
                | HomeOffer (PreparedBodySnapshot _ _ rows _) accepted <- donors
                , Just units@(HomePreparation plan _) <- [at rows]
                , homeCompatible env (homePlanOriginal plan)]
          writeIORef offered (Just candidates)
          pure candidates
    _ -> pure (pure [])
  current <- readMVar (cachedHomeUnits cache)
  pure (HomeViews (at current) search)
  where at rows = key >>= \selected -> lookupOwnerEntry owner selected rows

prepareHomeSupport :: PreparedSiteEnvironment -> HscEnv -> ModLocation -> Map String Id
  -> PreparedBodyCache -> HomeSharing -> HomePlan -> Maybe HomeKey -> Maybe HomePreparation
  -> IO [(HomePreparation,ReboundOriginal -> IO ())] -> IO HomeSupport
prepareHomeSupport sites env location siblings cache sharing plan selected local offers = do
  disabled <- bodyReuseDisabled
  timing <- readTimingEnabled
  let original = homePlanOriginal plan
      owner = homePlanOwner plan
      reusable = homeCompatible env original
      keep key unit prepared = do
        allocation <- evaluate prepared >>= makeStableName
        let alternative = PreparedOriginalAlternative original prepared allocation
            incoming = HomePreparation plan (Map.singleton unit (originalAlternative alternative))
        modifyMVar_ (cachedHomeUnits cache) $ \known -> evaluate
          (Map.insertWith (Map.unionWith mergeHomePreparation) owner (Map.singleton key incoming) known)
      ready body = PreparedModuleTask (pmIdentityResolver body) (pure body)
      alternatives part (HomePreparation _ units) =
        maybe [] Sites.orderedAlternatives (Map.lookup part units)
      -- A sibling has its own resolver even for an identical canonical key.
      -- Re-establish the receiver's type syntax and site carrier before use.
      borrow _ _ [] = pure Nothing
      borrow key part ((PreparedOriginalAlternative _ body token,accept):rest) = do
        rebound <- rebindOriginal sites siblings
          (captureIdentityResolver env (Just (hm_iface (finalizedHomeModInfo original)))) body
        case rebound of
          Nothing -> borrow key part rest
          Just prepared -> do
            current <- attachHomeEntries original prepared
            unless disabled $ do
              keep key part current
              accept (ReboundOriginal token current)
            pure (Just current)
      lookupUnit key part = do
        let here = maybe [] (alternatives part) local
        case [body | PreparedOriginalAlternative issued body _ <- here
              , sameFinalizedInterfaceOwner original issued
              , preparedSiteDependenciesMatch sites siblings body] of
          body:_ -> pure (Just body)
          [] -> do
            -- A concurrent sender can contribute a disjoint unit from a
            -- separate decoding of the same version. Its entry view is local
            -- to that decoding until this transfer.
            rebound <- borrow key part
              [(row,const (pure ())) | row@(PreparedOriginalAlternative issued _ _) <- here
                , not (sameFinalizedInterfaceOwner original issued)]
            case rebound of
              Just body -> pure (Just body)
              Nothing -> do
                donors <- offers
                borrow key part [(row,accept) | (units,accept) <- donors, row <- alternatives part units]
      acquire unit = do
        let part = homeUnitKey unit
            key = if reusable then selected else Nothing
        hit <- maybe (pure Nothing) (\version -> lookupUnit version part) key
        case hit of
          Just body | not disabled -> pure (PreparedBodyReused,ready body)
          _ -> do
            PreparedModuleTask resolver run <- acquireHomeUnit sites env location siblings unit
            let observation = if isJust hit then PreparedBodyDisabled else PreparedBodyMiss
                task = PreparedModuleTask resolver $ do
                  emitCount timing "original_home_prepared_core_groups" (fromIntegral (homeUnitGroupCount unit))
                  run
                lower = case key of
                    Nothing -> runPreparedModuleTask task
                    Just version -> do
                      let strategy = if disabled then IndependentOriginal else homeLowering sharing
                      issued <- lowerOriginal strategy (SelectedHome version part) sites siblings task
                      body <- attachHomeEntries original issued
                      keep version part body
                      pure body
            pure (observation,PreparedModuleTask resolver lower)
  pure (HomeSupport plan acquire)

-- Full original groups share the retained body owner with recovered subsets.
-- Canonical version and current site dependencies admit preparation separately;
-- a changed site witness can still reuse validated immutable decoded Core.
newPreparedOriginalModuleTaskPreparer :: HscEnv -> PreparedBodyCache -> ExactScope
  -> IO (Map String Id -> Module
    -> IO (Maybe (AdmittedFinalizedOriginal,PreparedBodyReuse,PreparedModuleTask)))
newPreparedOriginalModuleTaskPreparer env cache scope = do
  admittedScope <- admitOriginalRecoveryScope env scope
  newPreparedOriginalTaskPreparer env cache (\_ _ -> pure IndependentOriginal)
    (originalVersionInRecoveryScope admittedScope)
    (recoverAdmittedFinalizedOriginalWithPrevious admittedScope)

-- World acquisition supplies the same opaque input used by its compiler
-- loader. Only reached executable demand enters the existing recovery cache.
newPreparedCanonicalModuleTaskPreparer :: HscEnv -> PreparedBodyCache
  -> CanonicalOriginalInputs -> (OriginalReceiver -> OriginalVersion -> IO OriginalLowering)
  -> IO (Map String Id -> Module
    -> IO (Maybe (AdmittedFinalizedOriginal,PreparedBodyReuse,PreparedModuleTask)))
newPreparedCanonicalModuleTaskPreparer env cache inputs =
  newPreparedCanonicalModuleTaskPreparerWithLookup env cache (lookupCanonicalOriginalInput inputs)

newPreparedCanonicalModuleTaskPreparerWithLookup :: HscEnv -> PreparedBodyCache
  -> (Module -> Maybe CanonicalOriginalInput) -> (OriginalReceiver -> OriginalVersion -> IO OriginalLowering)
  -> IO (Map String Id -> Module
    -> IO (Maybe (AdmittedFinalizedOriginal,PreparedBodyReuse,PreparedModuleTask)))
newPreparedCanonicalModuleTaskPreparerWithLookup env cache lookupInput inherit = do
  timing <- readTimingEnabled
  prepare <- newPreparedOriginalTaskPreparer env cache inherit
    (\owner -> lookupInput owner >>= canonicalOriginalVersion)
    (recoverCanonical env lookupInput)
  pure $ \siblings owner -> do
    acquired <- prepare siblings owner
    forM_ acquired $ \(_,reuse,_) -> do
      emitCount timing "world.cell.canonical_body_acquisitions" 1
      when (reuse == PreparedBodyReused) (emitCount timing "world.cell.canonical_body_cache_hits" 1)
    pure acquired

-- Both acquisition routes share version selection, site validation, decoded
-- Core alternatives and body preparation. Neither cache hit changes custody.
newPreparedOriginalTaskPreparer :: HscEnv -> PreparedBodyCache
  -> (OriginalReceiver -> OriginalVersion -> IO OriginalLowering)
  -> (Module -> Maybe OriginalVersion)
  -> OriginalRecovery
  -> IO (Map String Id -> Module
    -> IO (Maybe (AdmittedFinalizedOriginal,PreparedBodyReuse,PreparedModuleTask)))
newPreparedOriginalTaskPreparer env cache inherit versionFor recover = do
  disabled <- bodyReuseDisabled
  siteEnvironment <- resolvePreparedSiteEnvironment env
  pure $ \siblings owner -> do
    let key = versionFor owner
    strategy <- maybe (pure IndependentOriginal) (inherit (OriginalReceiver env siteEnvironment siblings)) key
    alternatives <- maybe (pure Sites.emptyOrderedAlternatives) (\version -> fromMaybe Sites.emptyOrderedAlternatives . lookupOwnerEntry owner version
      <$> readMVar (cachedOriginalModules cache)) key
    let rows = [(issued,prepared) | PreparedOriginalAlternative issued prepared _ <-
          Sites.orderedAlternatives alternatives]
        hit = listToMaybe [row | row@(_,prepared) <- rows
          , preparedSiteDependenciesMatch siteEnvironment siblings prepared]
        -- Choose the declaring module and body together. Another alternative
        -- may use the same original version with different site evidence.
        previous = (,) <$> key <*> (fst <$> (hit <|> listToMaybe rows))
    original <- recover owner previous
    case original of
      Nothing -> pure Nothing
      Just (version,admitted) -> case hit of
        Just (issued,prepared)
          | not disabled, key == Just version
          , sameFinalizedInterfaceOwner issued (admittedOriginalModule admitted) ->
            pure (Just (admitted,PreparedBodyReused,PreparedModuleTask (pmIdentityResolver prepared) (pure prepared)))
        _ -> do
          originalModule <- evaluate (admittedOriginalModule admitted)
          task@(PreparedModuleTask resolver _) <- acquirePreparedModuleWithSiteEnvironment siteEnvironment env
            (admittedOriginalLocation admitted) siblings originalModule
          let observation = case hit of
                Just _ | disabled -> PreparedBodyDisabled
                _ -> PreparedBodyMiss
              lowering | disabled || key /= Just version = IndependentOriginal
                       | otherwise = strategy
          pure (Just (admitted,observation,PreparedModuleTask resolver $ do
            prepared <- lowerOriginal lowering (FullOriginal version) siteEnvironment siblings task
              >>= attachHomeEntries originalModule
            allocation <- evaluate prepared >>= makeStableName
            modifyMVar_ (cachedOriginalModules cache)
              (pure . insertOriginalAlternative (originalVersionOwner version) version
                (PreparedOriginalAlternative originalModule prepared allocation))
            pure prepared))

preparedBodyKey :: ConstructorWorkerPolicy -> OwnerInterfaceContext -> Maybe FatOriginalVersion -> [CoreBind] -> PreparedBodyKey
preparedBodyKey workers context version bindings = case version of
  Nothing -> ContextBodyKey workers (Shared.ownerInterfaceIdentity context) census
  Just original -> FatBodyKey workers (Shared.ownerInterfaceIdentity context) original census
  where
    census = [map (getKey . varUnique) (bindersOf binding) | binding <- bindings]
    bindersOf (NonRec binder _) = [binder]
    bindersOf (Rec pairs) = map fst pairs

-- | Prepare one owner's recovered bodies, answering from 'PreparedBodyCache'
-- when this daemon has already prepared exactly these groups for this owner.
-- A failure is never cached: it may simply not have been attempted with the
-- right toolchain state yet, the same rule 'OwnerInterfaceCache' follows.
prepareRecoveredBodies :: HscEnv -> OwnerInterfaceCache -> PreparedBodyCache
  -> Module -> [CoreBind] -> IO (Either RecoveredModuleFailure PreparedModule)
prepareRecoveredBodies hscEnv ownerCache bodyCache owner bindings = do
  prepare <- newPreparedBodyPreparer hscEnv ownerCache bodyCache
  prepare owner bindings

-- | The returned request preparer captures one admitted interface environment.
-- Callers cannot substitute another environment while reusing its site cache.
newPreparedBodyPreparer :: HscEnv -> OwnerInterfaceCache -> PreparedBodyCache
  -> IO (Module -> [CoreBind] -> IO (Either RecoveredModuleFailure PreparedModule))
newPreparedBodyPreparer env owners stable = do
  acquire <- newPreparedBodyTaskPreparer env owners stable
  pure $ \owner bindings -> acquire owner bindings >>= either (pure . Left) runPreparedBodyTask

newtype PreparedBodyTask = PreparedBodyTask (IO (Either RecoveredModuleFailure PreparedModule))

runPreparedBodyTask :: PreparedBodyTask -> IO (Either RecoveredModuleFailure PreparedModule)
runPreparedBodyTask (PreparedBodyTask action) = action

-- | Each original private component keeps its own prepared body and evidence
-- arena. Growing demand adds units without replacing completed siblings.
-- The task owns the Core selection. Completed assemblies retain only the
-- issuing version and exact ordinal rosters paired with their prepared units.
data PreparedComponents = PreparedComponents
  { componentsVersion :: !FatOriginalVersion
  , componentsGroupCount :: !Int
  , componentsContext :: !OwnerInterfaceContext
  , componentsWorkers :: !PreparedUnit
  , componentsBodies :: !(Map Int ([Int],PreparedUnit))
  }

-- Within one compiler and profile, a group is addressed by this origin
-- and its ordinal in the unit's complete STG roster. The component number
-- comes from the unfiltered Core outline, independent of demand order.
data PreparedUnitOrigin = PreparedUnitOrigin !FatOriginalVersion !FatPreparationUnit
  deriving (Eq,Ord)

-- Only a live cache key includes the declaring context issuer. Site
-- authority remains independently checked by the prepared-body owner.
data PreparedUnitKey = PreparedUnitKey !PreparedUnitOrigin !Unique
  deriving (Eq,Ord)

-- The actual completed input stays alive with its spelling view. StableName
-- compares only these ephemeral objects; it grants no compiler authority and
-- never enters a durable identity. A false miss only recomputes derived facts.
data PreparedUnit = PreparedUnit PreparedUnitKey PreparedModule
  (StableName PreparedModule) PreparedModule PreparedReferenceGroups !(Maybe Unique)

-- The declaring context in the cache key does not identify imported site
-- authority. Only the preparer that checked a pending site variant may
-- complete it. Pure bodies coalesce across preparers, and carried rows
-- have already passed dependency checks at acquisition.
issuedForSites :: Unique -> PreparedUnit -> Bool
issuedForSites scope (PreparedUnit _ _ _ _ _ issued) = maybe True (== scope) issued

preparedUnitKey :: PreparedUnit -> PreparedUnitKey
preparedUnitKey (PreparedUnit key _ _ _ _ _) = key

preparedUnitOrigin :: PreparedUnit -> PreparedUnitOrigin
preparedUnitOrigin unit = case preparedUnitKey unit of PreparedUnitKey origin _ -> origin

preparedUnitModule :: PreparedUnit -> PreparedModule
preparedUnitModule (PreparedUnit _ _ _ view _ _) = view

-- The cache evicts these facts with their exact body. No request, projected
-- reachability, retained-generation map or consuming entry is captured.
preparedUnitReferences :: PreparedUnit -> PreparedReferenceGroups
preparedUnitReferences (PreparedUnit _ _ _ _ groups _) = groups

samePreparedUnit :: PreparedUnit -> PreparedUnit -> Bool
samePreparedUnit (PreparedUnit key _ identity _ _ _) (PreparedUnit key' _ identity' _ _ _) =
  key == key' && identity == identity'

preparedUnitProjections :: PreparedBodyCache -> PreparedUnit -> IO (Map Word32 PackageGroupDonor)
preparedUnitProjections cache unit = do
  buckets <- readMVar (cachedFatComponents cache)
  case Map.lookup (pmModule (preparedUnitModule unit)) buckets of
    Nothing -> pure Map.empty
    Just bucket -> Shared.lookupCompletedLoadCache bucket (preparedUnitKey unit) >>= \case
      Just (CompletedFatComponent _ issued groups) | samePreparedUnit unit issued -> pure groups
      _ -> pure Map.empty

retainPreparedUnitProjections :: PreparedBodyCache -> PreparedUnit -> Map Word32 PackageGroupDonor -> IO ()
retainPreparedUnitProjections cache unit additions = unless (Map.null additions) $ do
  buckets <- readMVar (cachedFatComponents cache)
  forM_ (Map.lookup (pmModule (preparedUnitModule unit)) buckets) $ \bucket ->
    Shared.adjustCompletedLoad bucket (preparedUnitKey unit) $ \prior@(CompletedFatComponent origin issued known) ->
      if samePreparedUnit unit issued && not (preparedUsesSiteAuthority (preparedUnitModule issued))
        then CompletedFatComponent origin issued (Map.union additions known)
        else prior

issuePreparedUnit :: Maybe Unique -> PreparedUnitKey -> (PreparedModule -> PreparedModule)
  -> PreparedModule -> IO PreparedUnit
issuePreparedUnit scope key view raw = do
  completed <- evaluate raw
  unless (preparedUsesSiteAuthority completed == isJust scope
      && isJust (preparedSiteDependencies completed) == isJust scope)
    (fail "prepared unit lacks matching site dependency evidence")
  identity <- makeStableName completed
  let issued = view completed
      groups = preparedReferenceGroups (pmModule issued) (map fst (pmBindings issued))
  pure (PreparedUnit key completed identity issued groups scope)

data PreparedUnitTask = PreparedUnitTask PreparedUnitKey
  (IO (Either RecoveredModuleFailure PreparedUnit))

data PreparedComponentTask = PreparedComponentTask
  { componentTaskSelection :: FatIfaceSelection
  , componentTaskContext :: OwnerInterfaceContext
  , componentTaskSites :: !Unique
  , componentKnown :: Map PreparedUnitKey PreparedUnit
  , componentPending :: [PreparedUnitTask]
  }

preparedComponentTaskKnown :: PreparedComponentTask -> Map PreparedUnitKey PreparedUnit
preparedComponentTaskKnown = componentKnown

preparedComponentTaskPending :: PreparedComponentTask -> [PreparedUnitTask]
preparedComponentTaskPending = componentPending

preparedUnitTaskKey :: PreparedUnitTask -> PreparedUnitKey
preparedUnitTaskKey (PreparedUnitTask key _) = key

runPreparedUnitTask :: PreparedUnitTask -> IO (Either RecoveredModuleFailure PreparedUnit)
runPreparedUnitTask = runPreparedUnitTaskWithTiming Nothing Nothing

runPreparedUnitTaskWithTiming :: Maybe ReuseContext -> Maybe TaskAttempt -> PreparedUnitTask
  -> IO (Either RecoveredModuleFailure PreparedUnit)
runPreparedUnitTaskWithTiming context attempt (PreparedUnitTask (PreparedUnitKey (PreparedUnitOrigin version unit) issuer) action) = do
  timing <- readTimingEnabled
  let (interface,core) = fatOriginalFingerprints version
      component = case unit of
        OriginalComponent ordinal -> OriginalComponentTask ordinal
        ConstructorWorkers -> ConstructorWorkersTask
      owner = TaskOwner (fatOriginalOwner version) (Just (show interface ++ ":" ++ show core))
        (Just (fromIntegral (hashUnique issuer))) component
  timeTaskDetailPhase timing "prepared_graph" "prepared_stg_task_service" context attempt owner action

finishPreparedComponentTask :: PreparedComponentTask -> Map PreparedUnitKey PreparedUnit
  -> Either RecoveredModuleFailure PreparedComponents
finishPreparedComponentTask task completed = do
  let selection = componentTaskSelection task
      context = componentTaskContext task
      version = fatSelectionVersion selection
      owner = fatOriginalOwner version
      key unit = PreparedUnitKey (PreparedUnitOrigin version unit) (Shared.ownerInterfaceIdentity context)
      lookupUnit unit =
        let expected = key unit
            carried = Map.lookup expected (preparedComponentTaskKnown task)
            supplied = Map.lookup expected completed
            invalid = Left (RecoveredModulePreparationFailure owner "component completion has a different origin or issuer")
        in case (carried,supplied) of
          (Just previous,Just next) | not (samePreparedUnit previous next) -> invalid
          (Just previous,_) -> Right previous
          (_,Just next)
            | preparedUnitKey next /= expected -> invalid
            | issuedForSites (componentTaskSites task) next -> Right next
            | otherwise -> Left (RecoveredModulePreparationFailure owner "component completion has stale site authority")
          _ -> Left (RecoveredModulePreparationFailure owner "component unit did not complete")
  workers <- lookupUnit ConstructorWorkers
  bodies <- forM (fatSelectionComponents selection) $ \component -> do
    unless (fatComponentVersion component == version)
      (Left (RecoveredModulePreparationFailure owner "component has a different defining version"))
    let ordinal = fatComponentOrdinal component
        roster = fatComponentOrdinals component
    prepared <- lookupUnit (OriginalComponent ordinal)
    roster `seq` pure (ordinal,(roster,prepared))
  pure (PreparedComponents version (fatSelectionPreparedGroupCount selection) context workers (Map.fromList bodies))

runPreparedComponentTask :: PreparedComponentTask -> IO (Either RecoveredModuleFailure PreparedComponents)
runPreparedComponentTask task = do
  outcomes <- forM (preparedComponentTaskPending task) $ \unit ->
    fmap (fmap ((,) (preparedUnitTaskKey unit))) (runPreparedUnitTask unit)
  pure (sequence outcomes >>= finishPreparedComponentTask task . Map.fromList)

preparedComponentUnitRows :: PreparedComponents -> Map PreparedUnitKey PreparedUnit
preparedComponentUnitRows selected = Map.fromList
  [ (preparedUnitKey unit,unit) | unit <- preparedComponentUnits selected ]

preparedComponentUnits :: PreparedComponents -> [PreparedUnit]
preparedComponentUnits selected = componentsWorkers selected : map snd (Map.elems (componentsBodies selected))

preparedComponentVersion :: PreparedComponents -> FatOriginalVersion
preparedComponentVersion = componentsVersion

includesPreparedComponents :: PreparedComponents -> PreparedComponents -> Bool
includesPreparedComponents larger smaller =
  samePreparedUnit (componentsWorkers smaller) (componentsWorkers larger)
    && Map.isSubmapOfBy (\(_,a) (_,b) -> samePreparedUnit a b)
      (componentsBodies smaller) (componentsBodies larger)

-- The retained bytes are the exact immutable input decoded for this context, never
-- reconstructed from a later package lookup. HOME contexts have no package proof.
preparedComponentInterfaceBody :: PreparedComponents -> Maybe ArtifactBytes
preparedComponentInterfaceBody = ownerInterfaceBytes . componentsContext

componentRows :: PreparedComponents -> [([Int],PreparedModule)]
componentRows = map (\(roster,unit) -> (roster,preparedUnitModule unit))
  . Map.elems . componentsBodies

preparedComponentModules :: PreparedComponents -> [PreparedModule]
preparedComponentModules = map preparedUnitModule . preparedComponentUnits

validatePreparedComponents :: PreparedComponents -> IO ()
validatePreparedComponents selected = checkComponentSelection (preparedComponentVersion selected) (componentsGroupCount selected)
  (preparedUnitModule (componentsWorkers selected)) (componentRows selected)

newPreparedComponentUnitsPreparer :: HscEnv -> OwnerInterfaceCache -> PreparedBodyCache
  -> IO (Maybe PreparedComponents -> FatIfaceSelection -> IO (Either RecoveredModuleFailure PreparedComponentTask))
newPreparedComponentUnitsPreparer = newPreparedComponentUnitsPreparerUsing Nothing

newPreparedComponentUnitsPreparerWithPackages :: PackagePreparationContext -> HscEnv -> OwnerInterfaceCache -> PreparedBodyCache
  -> IO (Maybe PreparedComponents -> FatIfaceSelection -> IO (Either RecoveredModuleFailure PreparedComponentTask))
newPreparedComponentUnitsPreparerWithPackages packages = newPreparedComponentUnitsPreparerUsing (Just packages)

newPreparedComponentUnitsPreparerUsing :: Maybe PackagePreparationContext -> HscEnv -> OwnerInterfaceCache -> PreparedBodyCache
  -> IO (Maybe PreparedComponents -> FatIfaceSelection -> IO (Either RecoveredModuleFailure PreparedComponentTask))
newPreparedComponentUnitsPreparerUsing packages env owners stable = do
  forM_ packages $ \selected -> do
    let actual = nameCacheIdentity (hsc_NC env)
        expected = nameCacheIdentity (hsc_NC (packagePreparationEnvironment selected))
    unless (actual == expected)
      (throwIO PackagePreparationNameCacheMismatch)
  disabled <- bodyReuseDisabled
  environment <- resolvePreparedSiteEnvironment env
  siteScope <- newUnique
  acquireSite <- newPreparedBodyTaskPreparerWithSiteEnvironment environment env owners stable
  timing <- readTimingEnabled
  pure $ \previous selection -> do
    let version = fatSelectionVersion selection
        owner = fatOriginalOwner version
        components = sortOn fatComponentOrdinal (fatSelectionComponents selection)
        packageContext = case packages of
          Just selected | not (isHomeUnit (hsc_home_unit env) (moduleUnit owner)) -> Just selected
          _ -> Nothing
        definingEnvironment = maybe env packagePreparationEnvironment packageContext
    resolved <- acquireRecoveredContext definingEnvironment owners owner
    case resolved of
      Left failure -> pure (Left failure)
      Right context | not (ownerInterfaceMatchesOriginal context version) ->
        pure (Left (RecoveredModuleInterfaceFailure owner "declaring context differs from exact original interface"))
      Right context -> do
        bucket <- modifyMVar (cachedFatComponents stable) $ \buckets -> case Map.lookup owner buckets of
          Just cache -> pure (buckets,cache)
          Nothing -> do
            cache <- Shared.newLoadCache
            pure (Map.insert owner cache buckets,cache)
        let contextIdentity = Shared.ownerInterfaceIdentity context
            key unit = PreparedUnitKey (PreparedUnitOrigin version unit) contextIdentity
            reusable = case previous of
              Just old | not disabled && preparedComponentVersion old == version
                && sameOwnerInterfaceContext context (componentsContext old) -> preparedComponentUnitRows old
              _ -> Map.empty
            wrap unit action = PreparedUnitTask (key unit) $ do
              outcome <- trySynchronous action
              pure (either (Left . RecoveredModulePreparationFailure owner) Right outcome)
            acquire selected = do
              let unit = maybe ConstructorWorkers (OriginalComponent . fatComponentOrdinal) selected
                  bindings = maybe [] (IntMap.elems . fatComponentBindings) selected
                  workers = maybe IncludeConstructorWorkers (const OmitConstructorWorkers) selected
                  spellings = maybe id (issueComponentSpellings "$tp.package.") selected
                  inputs = workerTyCons workers (ownerInterfaceTyCons context)
              cached <- fmap completedFatUnit <$> Shared.lookupCompletedLoadCache bucket (key unit)
              let old = Map.lookup (key unit) reusable `orElse` cached
                  pureUnit = maybe (intrinsicFree (censusPreparedIntrinsics inputs bindings))
                    (not . preparedUsesSiteAuthority . preparedUnitModule) old
              case old of
                Just prepared | not disabled
                  , preparedSiteDependenciesMatch environment Map.empty (preparedUnitModule prepared) ->
                    pure (Right (Left (key unit,prepared)))
                _ | pureUnit -> do
                  acquired <- acquireRecoveredWithWorkers workers (Just environment) definingEnvironment owner context bindings
                  pure $ fmap (\task -> Right (wrap unit $ do
                    let issue = do
                          output <- runPreparedModuleTask task
                          forM_ selected $ \component -> do
                            emitCount timing "prepared_recover_component_new_groups"
                              (fromIntegral (length (fatComponentOrdinals component)))
                            whenDisabled cached component
                          issuePreparedUnit Nothing (key unit) spellings output
                    if disabled then issue else completedFatUnit <$> Shared.lookupLoadCache bucket (key unit)
                      (CompletedFatComponent (case packageContext of
                        Just (PackagePreparationContext identity _) -> Just identity
                        Nothing -> Nothing) <$> issue <*> pure Map.empty))) acquired
                _ -> do
                  acquired <- acquireSite workers (Just version) owner bindings
                  pure $ fmap (\task -> Right (wrap unit $ do
                    raw <- runPreparedBodyTask task >>= either (fail . show) pure
                    issuePreparedUnit (Just siteScope) (key unit) spellings raw)) acquired
            whenDisabled hit component = case hit of
              Just _ | disabled -> emitCount timing "prepared_recover_component_disabled_groups"
                (fromIntegral (length (fatComponentOrdinals component)))
              _ -> pure ()
            orElse (Just value) _ = Just value
            orElse Nothing other = other
        emitCount timing "prepared_recover_component_demanded_groups" (fromIntegral (fatSelectionDemandedGroupCount selection))
        emitCount timing "prepared_recover_component_prepared_groups" (fromIntegral (fatSelectionPreparedGroupCount selection))
        plans <- mapM acquire (Nothing : map Just components)
        pure $ do
          units <- sequence plans
          pure (PreparedComponentTask selection context siteScope
            (Map.fromList [known | Left known <- units]) [task | Right task <- units])

issueComponentSpellings :: String -> CoreComponent source -> PreparedModule -> PreparedModule
issueComponentSpellings prefix component prepared = prepared
  { preparedStableTopSpellings = Map.fromList
      [(varName binder, choose (Text.pack (prefix
          ++ show (fatComponentOrdinal component) ++ "." ++ show ordinal)))
      | (ordinal,binder) <- zip [0 :: Int ..] allTops
      , not (isExternalName (varName binder))] }
  where
    allTops = concatMap (preparedTopBinders . fst) (pmBindings prepared)
    reserved = fatComponentReservedSpellings component
    choose stem | stem `Set.notMember` reserved = stem
    choose stem = head [candidate | suffix <- [1 :: Int ..]
      , let candidate = stem <> Text.pack (".reserved." ++ show suffix)
      , candidate `Set.notMember` reserved]

preparedTopBinders :: CgStgTopBinding -> [Id]
preparedTopBinders (StgTopStringLit identifier _) = [identifier]
preparedTopBinders (StgTopLifted (StgNonRec identifier _)) = [identifier]
preparedTopBinders (StgTopLifted (StgRec pairs)) = map fst pairs

-- Rebound units must have been checked and attached to this receiver's
-- actual original. Equal module names or disjoint coordinates alone cannot
-- establish that they came from the same Core and interface.
validateHomeUnits :: NonEmpty PreparedModule -> Bool
validateHomeUnits (first :| rest) = case (pmCoverage first, preparedExpectedEntries first) of
  (HomeComponent (HomeCoordinates _ width), HomeEntries original) ->
    let agrees item = case (pmCoverage item, preparedExpectedEntries item) of
          (HomeComponent (HomeCoordinates key otherWidth), HomeEntries other) ->
            sameFinalizedInterfaceOwner original other && pmHasOriginalRoster item
              && otherWidth == width && homeUnitSlot key < width
              && (key /= ConstructorWorkers || constructorWorkerUnit item)
          _ -> False
        units = first : rest
        owner = cg_module (finalizedTidyGuts original)
    in all agrees units && distinct (map pmHomeUnit units) && disjointComponents owner units
  _ -> False

distinct :: Ord a => [a] -> Bool
distinct xs = length xs == Set.size (Set.fromList xs)

constructorWorkerUnit :: PreparedModule -> Bool
constructorWorkerUnit workers = Map.null (pmStableTopSpellings workers)
  && all (isJust . isDataConWorkId_maybe) (concatMap (preparedTopBinders . fst) (pmBindings workers))

disjointComponents :: Module -> [PreparedModule] -> Bool
disjointComponents owner prepared =
  all ((== owner) . pmModule) prepared
    && distinct [varName binder | item <- prepared, (binding,_) <- pmBindings item
                               , binder <- preparedTopBinders binding]
    && distinct (concatMap (Map.elems . pmStableTopSpellings) prepared)
    && tagsDisjoint && isJust (mergeConsistentIds (map pmSitedSiblings prepared))
  where
    tagsDisjoint = snd (foldl' (\(known,valid) item ->
        (plusNameEnv known (pmTagSigs item), valid && disjointNameEnv known (pmTagSigs item)))
        (emptyNameEnv,True) prepared)

-- Every component retains its own graph and provenance. Validation checks
-- the disjoint original roster and declaring context without flattening arenas.
checkComponentSelection :: FatOriginalVersion -> Int -> PreparedModule -> [([Int],PreparedModule)]
  -> IO ()
checkComponentSelection version expectedCount workers units = do
  timing <- readTimingEnabled
  emitCount timing "prepared_recover_declaring_context_checks" (fromIntegral (1 + length units))
  let owner = fatOriginalOwner version
      rosters = map fst units
      supplied = concat rosters
      prepared = workers : map snd (sortOn (minimum . fst) units)
      context = case preparedExpectedEntries workers of
        DeclaringEntries declared -> Just declared
        _ -> Nothing
      consistentContext item = case (context, preparedExpectedEntries item) of
        (Just declared, DeclaringEntries other) -> sameOwnerInterfaceContext declared other
          && ownerInterfaceMatchesOriginal other version
        _ -> False
  unless (not (null units)
      && constructorWorkerUnit workers && disjointComponents owner prepared
      && all ((== ExactBodySubset) . pmCoverage) prepared
      -- finishPreparedComponentTask consumes each selected component directly.
      -- Duplicate anchors overwrite a row and duplicate ordinals shrink the set.
      && length supplied == expectedCount && Set.size (Set.fromList supplied) == expectedCount
      && all consistentContext prepared)
    (ioError (userError "canonical fat component assembly has inconsistent or overlapping evidence"))

-- Shared owner facts may occur in several units, but conflicting typed
-- identities cannot be hidden by the order of component assembly.
mergeConsistentIds :: Ord key => [Map key Id] -> Maybe (Map key Id)
mergeConsistentIds = foldl' addMap (Just Map.empty)
  where
    addMap known incoming = foldl' addId known (Map.toAscList incoming)
    addId Nothing _ = Nothing
    addId (Just known) (key, incoming) = case Map.lookup key known of
      Nothing -> Just (Map.insert key incoming known)
      Just previous
        | varName previous == varName incoming && eqType (idType previous) (idType incoming) -> Just known
        | otherwise -> Nothing

-- | Exact defining/site context acquisition stays on the coordinator. Tasks
-- contain only immutable inputs, lowering and short exact-body cache commits.
newPreparedBodyTaskPreparer :: HscEnv -> OwnerInterfaceCache -> PreparedBodyCache
  -> IO (Module -> [CoreBind] -> IO (Either RecoveredModuleFailure PreparedBodyTask))
newPreparedBodyTaskPreparer env owners bodyCache = do
  environment <- resolvePreparedSiteEnvironment env
  acquire <- newPreparedBodyTaskPreparerWithSiteEnvironment environment env owners bodyCache
  pure (acquire IncludeConstructorWorkers Nothing)

newPreparedBodyTaskPreparerWithSiteEnvironment :: PreparedSiteEnvironment -> HscEnv
  -> OwnerInterfaceCache -> PreparedBodyCache
  -> IO (ConstructorWorkerPolicy -> Maybe FatOriginalVersion -> Module -> [CoreBind] -> IO (Either RecoveredModuleFailure PreparedBodyTask))
newPreparedBodyTaskPreparerWithSiteEnvironment environment env owners bodyCache = do
  disabled <- bodyReuseDisabled
  timing <- readTimingEnabled
  scoped <- newMVar Map.empty
  pure $ \workers version owner bindings -> do
    resolved <- acquireRecoveredContext env owners owner
    case resolved of
      Left failure -> pure (Left failure)
      Right context | maybe False (not . ownerInterfaceMatchesOriginal context) version ->
        pure (Left (RecoveredModuleInterfaceFailure owner "declaring context differs from exact original interface"))
      Right context -> do
        let stable = cachedExactBodies bodyCache
            key = preparedBodyKey workers context version bindings
        stableHit <- lookupOwnerEntry owner key <$> readMVar stable
        scopedHit <- lookupOwnerEntry owner key <$> readMVar scoped
        let matching candidates = case filter (preparedSiteDependenciesMatch environment Map.empty)
              (maybe [] Sites.orderedAlternatives candidates) of
                hit:_ -> Just hit
                [] -> Nothing
            normalHit = matching stableHit `orElse` matching scopedHit
        case normalHit of
          Just hit | not disabled -> pure (Right (PreparedBodyTask (pure (Right hit))))
          _ -> do
            acquired <- acquireRecoveredWithWorkers workers (Just environment) env owner context bindings
            pure $ fmap (\task -> PreparedBodyTask $ do
              outcome <- trySynchronous (runPreparedModuleTask task)
              case outcome of
                Left reason -> pure (Left (RecoveredModulePreparationFailure owner reason))
                Right prepared -> do
                  if disabled && maybe False (const True) normalHit
                    then emitCount timing "prepared_recover_body_disabled_batches" 1 else pure ()
                  let cache = if preparedSiteDependenciesMatch environment Map.empty prepared then stable else scoped
                  modifyMVar_ cache (pure . Map.insertWith (Map.unionWith (flip mergePreparedVariants)) owner
                    (Map.singleton key (preparedVariant prepared)))
                  pure (Right prepared)) acquired
  where
    orElse (Just hit) _ = Just hit
    orElse Nothing other = other

-- | Acquire the defining context for an exact recovered group and prepare it
-- through the same owner as source modules.  In particular, this does not
-- manufacture a 'ModSummary' for a package module (whose source path may be
-- absent) or attach the group to the caller's module.
--
-- Defining-interface acquisition and typechecking
-- ('loadDefiningDetails') are the expensive, owner-only part of this call and
-- do not depend on 'bindings'; a daemon-lifetime 'OwnerInterfaceCache' lets a
-- re-preparation of the same owner (a later recovery round finds more of its
-- bindings) skip straight to 'prepareRecoveredModule'. Only a successful
-- read+typecheck is cached; see 'OwnerInterfaceCache'.
acquireRecoveredWithSiteContext :: Maybe PreparedSiteEnvironment -> HscEnv -> Module
  -> OwnerInterfaceContext -> [CoreBind] -> IO (Either RecoveredModuleFailure PreparedModuleTask)
acquireRecoveredWithSiteContext = acquireRecoveredWithWorkers IncludeConstructorWorkers

acquireRecoveredWithWorkers :: ConstructorWorkerPolicy -> Maybe PreparedSiteEnvironment -> HscEnv -> Module
  -> OwnerInterfaceContext -> [CoreBind] -> IO (Either RecoveredModuleFailure PreparedModuleTask)
acquireRecoveredWithWorkers workers environment hscEnv owner context bindings = do
  prepared <- trySynchronous $
    acquireTypedBindings (DeclaringEntries context) workers (Just (ownerInterfaceModIface context))
      environment RecoveredSubset hscEnv owner (ownerInterfaceLocation context)
      (ownerInterfaceTyCons context) (resolvePreparedSiblings bindings) Map.empty bindings
  pure $ case prepared of
    Left reason -> Left (RecoveredModulePreparationFailure owner reason)
    Right value -> Right value

-- Acquire only demanded defining interfaces through the existing context owner.
-- A supplied seal belongs to an already admitted import/product; absence asks
-- for a new capture at this active recovery boundary, never at the writer.
capturePreparedPackageInterfaces :: HscEnv -> OwnerInterfaceCache
  -> [(Module, Maybe BS.ByteString)]
  -> IO (Either RecoveredModuleFailure (Map Module ArtifactBytes))
capturePreparedPackageInterfaces env owners = foldM acquire (Right Map.empty)
  where
    acquire (Left failure) _ = pure (Left failure)
    acquire (Right captured) (owner, expected)
      | isHomeUnit (hsc_home_unit env) (moduleUnit owner) =
          pure (Left (RecoveredModuleInterfaceFailure owner "package interface capture refers to HOME"))
      | otherwise = do
          context <- acquireRecoveredContext env owners owner
          pure $ do
            actual <- context
            body <- maybe (Left (RecoveredModuleInterfaceFailure owner
              "package context lacks its captured interface bytes")) Right (ownerInterfaceBytes actual)
            unless (maybe True (== artifactDigestBytes body) expected)
              (Left (RecoveredModuleInterfaceFailure owner "captured package interface differs from required seal"))
            pure (Map.insert owner body captured)

acquireRecoveredContext :: HscEnv -> OwnerInterfaceCache -> Module
  -> IO (Either RecoveredModuleFailure OwnerInterfaceContext)
acquireRecoveredContext hscEnv ownerCache owner = do
  cached <- lookupOwnerInterface ownerCache owner
  case cached of
    Just hit -> pure (Right hit)
    Nothing -> do
      exact <- if isHomeUnit (hsc_home_unit hscEnv) (moduleUnit owner)
        then fmap (fmap (\iface -> (iface,logicalHomeLocation,Nothing))) (readHomeInterface hscEnv owner)
        else fmap (fmap (\(iface,location,body) -> (iface,location,Just body)))
          (readCapturedDefiningInterface hscEnv owner)
      case exact of
        Left (ExactInterfaceFinderFailure reason) ->
          pure (Left (RecoveredModuleFinderFailure owner reason))
        Left (ExactInterfaceReadFailure reason) ->
          pure (Left (RecoveredModuleInterfaceFailure owner reason))
        Right (iface, location, capturedBytes) -> do
          issued <- trySynchronous (Shared.issueOwnerInterfaceContext iface location
            (fmap (\body -> (hsc_NC hscEnv,body)) capturedBytes)
            (loadDefiningDetails hscEnv))
          case issued of
            Left reason -> pure (Left (RecoveredModuleInterfaceFailure owner reason))
            Right hit -> do
              cacheOwnerInterface ownerCache owner hit
              pure (Right hit)
  where
    -- CorePrep uses a source location for generated names and diagnostics.
    -- HOME interface custody is the decoded HPT owner above; this logical
    -- location is never registered with Finder or opened as an interface.
    logicalHomeLocation = let label = "<captured-home>/" ++ showSDocUnsafe (ppr owner) in ModLocation
      { ml_hs_file = Nothing, ml_hi_file = label, ml_dyn_hi_file = label
      , ml_obj_file = label, ml_dyn_obj_file = label, ml_hie_file = label }
    loadDefiningDetails :: HscEnv -> ModIface -> IO ([TyCon], Map Name Id)
    loadDefiningDetails env iface = do
      let doc = text "Tidepool recovered defining interface"
      -- Executable entry metadata belongs to the defining interface, even
      -- when an -O0 caller intentionally ignores optimization pragmas.
      let definingEnv = env { hsc_dflags = gopt_unset (hsc_dflags env) Opt_IgnoreInterfacePragmas }
      details <- initIfaceCheck doc definingEnv (typecheckIface iface)
      let types = md_types details
      pure (typeEnvTyCons types, Map.fromList [(varName identifier,identifier) | identifier <- typeEnvIds types])

trySynchronous :: IO a -> IO (Either String a)
trySynchronous action = do
  outcome <- try action
  case outcome of
    Left exception -> case (fromException exception :: Maybe SomeAsyncException) of
      Just async -> throwIO async
      Nothing -> pure (Left (displayException (exception :: SomeException)))
    Right value -> pure (Right value)

preparationFlags :: DynFlags -> DynFlags
preparationFlags flags = foldl' gopt_set
  (foldl' gopt_unset flags [Opt_StgLiftLams,Opt_ByteCode])
  [Opt_StgCSE,Opt_DoCoreLinting,Opt_DoStgLinting]

acquireBindingsWithScope :: IdentityResolver -> Bool -> PreparedEntryContext
  -> HscEnv -> Module -> ModLocation -> [TyCon] -> [CoreBind]
  -> BindingPreparation -> Map String Id -> [YieldSite] -> [PreparedSite] -> TypeGraph
  -> [SiteRejection] -> Maybe TyCon -> Maybe PreparedSiteDependencies -> IntrinsicCensus -> IO PreparedModuleTask
acquireBindingsWithScope resolver timing entries hscEnv thisModule location workers rewritten preparation
    siblings yieldSites sites graph rejections carrierTyCon dependencies census = do
  let preparedFlags = preparationFlags (hsc_dflags hscEnv)
      logger = hsc_logger hscEnv
      stgOptions = initStgPipelineOpts preparedFlags False
      originalTopNames = Set.fromList (map varName (bindersOfBinds rewritten))

  _ <- evaluate (Set.size originalTopNames)
  corePrepConfig <- initCorePrepConfig (hscEnv { hsc_dflags = preparedFlags })
  let lower = case preparation of
        DirectSource -> lowerGroup CompleteSourceModule workers rewritten
        RecoveredSubset -> lowerGroup ExactBodySubset workers rewritten
        PrepareHome (OneUnit unit) -> lowerUnit unit rewritten
        PrepareHome (EntireHome plan) -> lowerCompleteHome plan rewritten lowerUnit
      lowerUnit unit bindings = do
        let (plan,dataTyCons,spellings) = case unit of
              HomeWorkers home -> (home,workers,id)
              HomeBindings home component -> (home,[],issueComponentSpellings "$tp.home." component)
            key = homeUnitKey unit
            width = fromIntegral (homePlanGroupCount plan) + 1
        prepared <- lowerGroup (HomeComponent (HomeCoordinates key width)) dataTyCons bindings
        -- Check before narrowing, including every generated top. The first
        -- slot is fixed by the complete private component, never its rank.
        let count = length (pmBindings prepared)
            highest = toInteger (homeUnitSlot key) + toInteger width * toInteger (count - 1)
        when (count > 0 && highest > toInteger (maxBound :: Word32))
          (throwIO (HomeGroupOrdinalOverflow thisModule key highest))
        evaluate (spellings prepared)
      lowerGroup coverage dataTyCons optimizedCore = do
        let subsetScope = case coverage of
              CompleteSourceModule -> []
              _ -> recoveredSubsetScope thisModule optimizedCore
            interactiveVars = subsetScope ++ interactiveInScope (hsc_IC hscEnv)
            coreLint = lintCoreBindings preparedFlags CorePrep [] optimizedCore
        displayLintResults logger False (text "Tidepool prepared-STG pre-CorePrep")
          (text "optimized Core") coreLint
        preppedCore <- corePrepPgm logger corePrepConfig
          (initCorePrepPgmConfig preparedFlags interactiveVars)
          thisModule location optimizedCore dataTyCons
        -- CorePrep can expose a different original reference through aliases
        -- or constructor wrappers. Select exact declaring facts after that
        -- transformation; supplied definitions keep their own analyzed facts.
        externalScope <- case entries of
          ProvisionalEntries supplied | Map.null supplied -> pure []
          _ -> mapM canonicalReference (recoveredSubsetScope thisModule preppedCore)
        -- CorePrep's configured end-pass performs the post-preparation Core lint.
        let (initialStg, _, _) =
              coreToStg (initCoreToStgOpts preparedFlags) thisModule location preppedCore
        (stgBindings, tagSigs) <-
          stg2stgWithExternalScope logger (externalScope ++ interactiveVars) externalScope
            stgOptions thisModule initialStg
        pure PreparedModule
          { preparedIdentityResolver = resolver
          , preparedModule = thisModule
          , preparedCoverage = coverage
          , preparedRoster = OriginalRoster
          , preparedBindings = stgBindings
          , preparedOriginalTopNames = originalTopNames
          , preparedStableTopSpellings = Map.empty
          , preparedTagSigs = tagSigs
          , preparedSitedSiblings = siblings
          , preparedYieldSites = yieldSites
          , preparedPreparedSites = sites
          , preparedTypeGraph = graph
          , preparedSiteRejections = rejections
          , preparedRequestSiteTyCon = carrierTyCon
          , preparedAuthorityDependent = not (intrinsicFree census)
          , preparedSiteDependencies = dependencies
          , preparedIntrinsicNames = Set.fromList (intrinsicNames census)
          , preparedExpectedEntries = entries
          }
      -- Wired-in declarations are deliberately absent from interface files.
      -- Their exact Names carry GHC's canonical TyThing, including implicit
      -- constructor workers. All references retain the same owner/type check.
      canonicalEntry name = case expectedEntry entries name of
        Just original -> Just original
        Nothing -> case wiredInNameTyThing_maybe name of
          Just (AnId original) -> Just original
          _ -> Nothing
      canonicalReference reference = case canonicalEntry (varName reference) of
        Just original
          | varName original == varName reference
          , nameModule_maybe (varName original) == Just thisModule
          , eqType (idType original) (idType reference) -> pure original
          | otherwise -> ioError (userError ("recovered external entry identity/type mismatch: "
              ++ showSDocUnsafe (ppr reference)))
        Nothing -> ioError (userError ("recovered external entry absent from declaring interface: "
          ++ showSDocUnsafe (ppr reference)))
  pure $ PreparedModuleTask resolver $
    timeModuleDetailPhase timing "prepared_graph" "prepared_stg_service" thisModule lower

-- Site elaboration preserves the binder roster. Complete preparation can
-- therefore freeze one resolver and site arena, partition its rewritten Core
-- by original ordinal, then reunite STG without rebasing any site numbers.
-- Never use this operation to combine independently acquired unit arenas.
lowerCompleteHome :: HomePlan -> [CoreBind]
  -> (HomeUnit -> [CoreBind] -> IO PreparedModule) -> IO PreparedModule
lowerCompleteHome plan rewritten lower = do
  let owner = homePlanOwner plan
      indexed = IntMap.fromDistinctAscList (zip [0..] rewritten)
      components = allCoreComponents (homeCore plan)
      bindings component = do
        let original = fatComponentBindings component
            selected = IntMap.restrictKeys indexed (IntMap.keysSet original)
            names = map varName . bindersOfBinds . IntMap.elems
        unless (names original == names selected) (throwIO (HomeUnitOwnerMismatch owner))
        lower (HomeBindings plan component) (IntMap.elems selected)
  unless (IntMap.size indexed == homePlanGroupCount plan
      && sum (map (IntMap.size . fatComponentBindings) components) == IntMap.size indexed)
    (throwIO (HomeUnitOwnerMismatch owner))
  -- An empty module still needs a complete, compiler-issued empty roster.
  units <- case (homeConstructorWorkers plan,components) of
    (Nothing,x:xs) -> (:|) <$> bindings x <*> traverse bindings xs
    _ -> (:|) <$> lower (HomeWorkers plan) [] <*> traverse bindings components
  unless (validateHomeUnits units) (throwIO (HomeUnitOwnerMismatch owner))
  let parts = NE.toList units
      ordered = sortOn fst (concatMap preparedBindingsWithOrdinals parts)
      tags = foldl' plusNameEnv emptyNameEnv (map pmTagSigs parts)
  pure (NE.head units)
    { preparedCoverage = CompleteSourceModule
    , preparedRoster = CompleteHomeRoster (map fst ordered)
    , preparedBindings = map snd ordered
    , preparedStableTopSpellings = Map.unions (map pmStableTopSpellings parts)
    , preparedTagSigs = tags
    }
