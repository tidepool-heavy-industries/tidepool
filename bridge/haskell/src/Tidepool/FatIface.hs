-- | Extract Core bindings from "fat" interface files (.hi compiled with
-- -fwrite-if-simplified-core). These contain mi_extra_decls: the full
-- post-optimization Core for ALL bindings including workers, loop-breakers,
-- and internal helpers that don't get normal unfoldings.
--
-- HOME reads consume the installed interface owner. Package reads bypass the
-- PIT (Package Interface Table), which replaces mi_extra_decls with a panic
-- thunk; package loadSysInterface therefore cannot supply defining bodies.
module Tidepool.FatIface
  ( FatIfaceCache, newFatIfaceCache, copyFatIfaceCache, selectFatIfaceCaches, evictFatIfaceMatching
  , FatIfaceSnapshot, mergeFatIfaceSnapshots, freezeFatIfaceCache, thawFatIfaceCache, selectFatIfaceSnapshot, restrictFatIfaceSnapshot
  , OwnerInterfaceSnapshot, mergeOwnerInterfaceSnapshots, freezeOwnerInterfaceCache, thawOwnerInterfaceCache, selectOwnerInterfaceSnapshot, restrictOwnerInterfaceSnapshot, lookupOwnerInterfaceSnapshot
  , FatIfaceLookup(..), FatIfaceMissing(..), lookupFatIfaceExact, lookupFatIfaceBodies
  , FatOriginalVersion, fatOriginalOwner, fatOriginalFingerprints
  , CoreOutline, CoreComponent, finalizedCoreOutline, selectCoreComponents
  , FatIfaceComponent, fatComponentVersion, fatComponentOrdinals
  , fatComponentBindings, fatComponentAllBinders, fatComponentOrdinal, fatComponentReservedSpellings
  , FatIfaceSelection, fatSelectionVersion, fatSelectionComponents
  , fatSelectionDemandedGroupCount, fatSelectionPreparedGroupCount
  , FatIfaceComponentLookup(..), lookupFatIfaceComponents, privateOriginalDependencies
  , ExactInterfaceFailure(..), readHomeInterface, readPackageInterface, readCapturedDefiningInterface
  , OwnerInterfaceContext, ownerInterfaceModIface, ownerInterfaceLocation, ownerInterfaceBytes, ownerInterfaceTyCons, ownerInterfaceEntries
  , sameOwnerInterfaceContext, ownerInterfaceMatchesOriginal, OwnerInterfaceCache, newOwnerInterfaceCache
  , copyOwnerInterfaceCache, mergeOwnerInterfaceCaches, selectOwnerInterfaceCaches, lookupOwnerInterface
  , cacheOwnerInterface, evictOwnerInterfaceMatching
  , lookupOwnerPackageCatalog, PackageDeclarationCatalog(..), packageDeclarationCatalog, packageWiredGlobals
  ) where

import GHC.Core (CoreBind, Bind(..))
import GHC.Core.FVs (exprSomeFreeVars)
import GHC.Core.TyCon (TyCon)
import GHC.Driver.Env (HscEnv, hsc_NC, hsc_dflags, hsc_FC, hsc_HUG, hsc_units, hsc_home_unit_maybe, hsc_home_unit, hsc_HPT)
import GHC.Types.Name (Name, nameModule_maybe, isExternalName, nameOccName)
import GHC.Types.Name.Occurrence (occNameString)
import GHC.Types.Name.Cache (NameCache(nsNames,nsUniqChar))
import qualified Data.Text as Text
import GHC.Types.Var (Id, isId, isLocalId)
import GHC.Types.Id (isFCallId, isPrimOpId_maybe)
import Data.Maybe (isJust)
import GHC.Types.Var (varName)
import GHC.Types.Unique.Set (nonDetEltsUniqSet)
import GHC.Types.Var.Env (emptyVarEnv, extendVarEnv, lookupVarEnv)
import GHC.Unit.Types (Module, moduleUnit, moduleName, mkModule, toUnitId)
import GHC.Unit.Module.ModGuts (CgGuts(..))
import Tidepool.FinalizedModule (FinalizedModule, finalizedTidyGuts)
import GHC.Unit.Module.ModIface (ModIface, mi_module, mi_extra_decls, mi_iface_hash, mi_final_exts)
import GHC.Utils.Fingerprint (Fingerprint)
import GHC.Utils.Outputable (showSDocUnsafe, ppr, text)

import GHC.Driver.Config.Finder (initFinderOpts)
import GHC.Unit.Finder (findExactModule, InstalledFindResult(..))
import GHC.Unit.Env (HomeUnitEnv(..))
import Tidepool.ArtifactBytes (ArtifactBytes, captureArtifactBytes, artifactBytes, artifactSha256)
import qualified Data.ByteString as BS
import GHC.Iface.Load (findAndReadIface, readIface)
import GHC.Iface.Errors.Types
  ( MissingInterfaceError(..), ReadInterfaceError(..) )
import GHC.IfaceToCore (tcTopIfaceBindings)
import GHC.Iface.Recomp.Binary (computeFingerprint, putNameLiterally)
import GHC.Tc.Utils.Monad (initIfaceCheck, initIfaceLcl)
import GHC.Types.TypeEnv (emptyTypeEnv)
import GHC.Data.Maybe (MaybeErr(..))
import Language.Haskell.Syntax.ImpExp (IsBootInterface(..))
import GHC.Unit.Module.Location (ModLocation, ml_hi_file)
import GHC.Unit.Home (isHomeUnit)
import GHC.Unit.Home.ModInfo (lookupHpt, hm_iface)

import Control.Concurrent.MVar
  (MVar, modifyMVar_, newMVar, readMVar)
import Control.Exception
  ( displayException, evaluate )
import Tidepool.FatIface.Internal
  ( OwnerInterfaceContext(..), CapturedPackage(..), PackageDeclarationCatalog(..)
  , packageDeclarationCatalog, packageWiredGlobals )
import Tidepool.FatIface.Internal qualified as Shared
import Tidepool.ExtractUtil (trySynchronous)
import Control.Monad.IO.Class (liftIO)
import Data.IORef (newIORef)
import qualified Data.Map.Strict as Map
import qualified Data.IntMap.Strict as IntMap
import qualified Data.IntSet as IntSet
import qualified Data.Set as Set
import Tidepool.Logging (LogValue(..), logTrace, readLogger)

-- | Exact recovery keeps absence distinct from an unreadable interface.
-- Missing definitions never become optimizer-unfolding executable bodies.
data FatIfaceMissing = NameWithoutModule | NoExtraDeclarations | BindingAbsent
  deriving (Eq, Show)

data FatIfaceLookup
  = FatIfaceFound [CoreBind]
  | FatIfaceMissing FatIfaceMissing
  | FatIfaceLoadFailure Module String

-- | An interface load is cached as an outcome, not as a map.  In particular,
-- an unreadable interface and an interface without extra declarations must not
-- become indistinguishable from a successfully loaded interface with no
-- matching binding.
data FatIfaceModule
  = FatIfaceBindings !(CoreOutline FatOriginalVersion)
  | FatIfaceNoExtraDeclarations
  | FatIfaceLoadFailureOutcome String

-- | Exact identity of one decoded original interface and its stored Core.
-- The interface fingerprint alone does not directly hash extra declarations.
data FatOriginalVersion = FatOriginalVersion !Module !Fingerprint !Fingerprint
  deriving (Eq, Ord)

fatOriginalOwner :: FatOriginalVersion -> Module
fatOriginalOwner (FatOriginalVersion owner _ _) = owner

fatOriginalFingerprints :: FatOriginalVersion -> (Fingerprint, Fingerprint)
fatOriginalFingerprints (FatOriginalVersion _ interface core) = (interface, core)

-- | One canonical undirected connected component of private references in an
-- original fat interface. Bindings retain their authoritative original group
-- ordinals; allBinders is the complete original binder census for scope checks.
type FatIfaceComponent = CoreComponent FatOriginalVersion

data CoreComponent source = CoreComponent
  { fatComponentVersion :: !source
  , fatComponentOrdinals :: ![Int]
  , fatComponentBindings :: !(IntMap.IntMap CoreBind)
  , fatComponentAllBinders :: ![Id]
  -- Shared by every component. Only forcing a private spelling needs this
  -- census, and it must include siblings outside the current selection.
  , fatComponentReservedSpellings :: Set.Set Text.Text
  }

fatComponentOrdinal :: CoreComponent source -> Int
fatComponentOrdinal component = case fatComponentOrdinals component of
  ordinal : _ -> ordinal
  [] -> error "FatIfaceComponent invariant: empty ordinal roster"

data FatIfaceSelection = FatIfaceSelection
  { fatSelectionVersion :: !FatOriginalVersion
  , fatSelectionComponents :: ![FatIfaceComponent]
  , fatSelectionDemandedGroupCount :: !Int
  , fatSelectionPreparedGroupCount :: !Int
  }

data FatIfaceComponentLookup
  = FatIfaceComponents FatIfaceSelection
  | FatIfaceComponentsMissing FatIfaceMissing
  | FatIfaceComponentsLoadFailure Module String

data ExactInterfaceFailure
  = ExactInterfaceFinderFailure String
  | ExactInterfaceReadFailure String
  deriving (Eq, Show)

lookupFatIfaceExact :: HscEnv -> FatIfaceCache -> Name -> IO FatIfaceLookup
lookupFatIfaceExact hscEnv cache name = case nameModule_maybe name of
  Nothing -> pure (FatIfaceMissing NameWithoutModule)
  Just modl -> lookupFatIfaceBodies hscEnv cache modl [name]

-- | Select original groups in defining order, including their private top
-- scope. GHC's fat decoder gives unadvertised tops internal Names, so they
-- cannot re-enter external-name recovery. External siblings remain ordinary
-- demand edges; this operation never prepares the whole defining module.
lookupFatIfaceBodies :: HscEnv -> FatIfaceCache -> Module -> [Name] -> IO FatIfaceLookup
lookupFatIfaceBodies hscEnv cache owner requested = do
  outcome <- lookupModuleOutcome hscEnv cache owner
  pure $ case outcome of
    FatIfaceBindings outline -> case traverse (\name -> Map.lookup name (outlineNames outline)) requested of
      Nothing -> FatIfaceMissing BindingAbsent
      Just roots ->
        -- The ordinal index already defines original order. Visit only the
        -- selected closure, even for a singleton in a large package module.
        case traverse (\ordinal -> IntMap.lookup ordinal (outlineGroups outline))
            (IntSet.toAscList (originalClosure (outlineDependencies outline) roots)) of
          Just bodies -> FatIfaceFound bodies
          Nothing -> FatIfaceLoadFailure owner "selected ordinal missing from original binding index"
    FatIfaceNoExtraDeclarations -> FatIfaceMissing NoExtraDeclarations
    FatIfaceLoadFailureOutcome reason -> FatIfaceLoadFailure owner reason

originalClosure :: IntMap.IntMap [Int] -> [Int] -> IntSet.IntSet
originalClosure dependencies = close IntSet.empty
  where
    close seen [] = seen
    close seen (ordinal : pending)
      | ordinal `IntSet.member` seen = close seen pending
      | otherwise = close (IntSet.insert ordinal seen)
          (IntMap.findWithDefault [] ordinal dependencies ++ pending)

-- | Resolve requested roots and retain each root's full canonical private
-- dependency component. The demand count follows actual local Id references;
-- the preparation count includes the full selected weak components.
lookupFatIfaceComponents
  :: HscEnv -> FatIfaceCache -> Module -> [Name] -> IO FatIfaceComponentLookup
lookupFatIfaceComponents hscEnv cache owner requested = do
  outcome <- lookupModuleOutcome hscEnv cache owner
  pure $ case outcome of
    FatIfaceBindings outline -> case selectCoreComponents outline requested of
      Nothing -> FatIfaceComponentsMissing BindingAbsent
      Just (demanded,components) ->
        FatIfaceComponents (FatIfaceSelection (outlineSource outline) components demanded
          (sum (map (length . fatComponentOrdinals) components)))
    FatIfaceNoExtraDeclarations -> FatIfaceComponentsMissing NoExtraDeclarations
    FatIfaceLoadFailureOutcome reason -> FatIfaceComponentsLoadFailure owner reason

-- | Each stable resolution context owns its decoded Core cache. Sharing
-- completion is an internal loading mechanism; callers cannot supply bodies.
newtype FatIfaceCache = FatIfaceCache (Shared.LoadCache Module FatIfaceModule)

newtype FatIfaceSnapshot = FatIfaceSnapshot (Shared.CompletedLoads Module FatIfaceModule)

mergeFatIfaceSnapshots :: FatIfaceSnapshot -> FatIfaceSnapshot -> FatIfaceSnapshot
mergeFatIfaceSnapshots (FatIfaceSnapshot earlier) (FatIfaceSnapshot later) =
  FatIfaceSnapshot (Shared.mergeCompletedLoads const earlier later)

freezeFatIfaceCache :: FatIfaceCache -> IO FatIfaceSnapshot
freezeFatIfaceCache (FatIfaceCache cache) = FatIfaceSnapshot <$> Shared.freezeLoadCache cache

thawFatIfaceCache :: FatIfaceSnapshot -> IO FatIfaceCache
thawFatIfaceCache (FatIfaceSnapshot snapshot) = FatIfaceCache <$> Shared.thawLoadCache snapshot

selectFatIfaceSnapshot :: (Module -> Bool) -> FatIfaceSnapshot -> FatIfaceSnapshot
selectFatIfaceSnapshot keep (FatIfaceSnapshot snapshot) =
  FatIfaceSnapshot (Shared.selectCompletedLoads (\owner _ -> keep owner) snapshot)

restrictFatIfaceSnapshot :: Set.Set Module -> FatIfaceSnapshot -> FatIfaceSnapshot
restrictFatIfaceSnapshot owners (FatIfaceSnapshot snapshot) =
  FatIfaceSnapshot (Shared.restrictCompletedLoads owners snapshot)

newFatIfaceCache :: IO FatIfaceCache
newFatIfaceCache = FatIfaceCache <$> Shared.newLoadCache

copyFatIfaceCache :: FatIfaceCache -> IO FatIfaceCache
copyFatIfaceCache (FatIfaceCache cache) = FatIfaceCache <$> Shared.copyLoadCache cache

selectFatIfaceCaches :: [(FatIfaceCache, Set.Set Module)] -> IO FatIfaceCache
selectFatIfaceCaches sources = FatIfaceCache <$> Shared.selectLoadCaches
  [(cache, owners) | (FatIfaceCache cache, owners) <- sources]

-- | Request-owned targets and changed private contexts can evict acceleration
-- without replacing another in-flight generation's eventual publication.
evictFatIfaceMatching :: FatIfaceCache -> (Module -> Bool) -> IO ()
evictFatIfaceMatching (FatIfaceCache cache) = Shared.evictLoadCache cache

lookupModuleOutcome :: HscEnv -> FatIfaceCache -> Module -> IO FatIfaceModule
lookupModuleOutcome env (FatIfaceCache cache) owner =
  Shared.lookupLoadCache cache owner (loadModuleExtraDecls env owner)

-- | Load and deserialize mi_extra_decls for a single module, retaining the
-- exact outcome for all selected-body callers.
-- Packages bypass the PIT cache, which strips mi_extra_decls.
loadModuleExtraDecls :: HscEnv -> Module -> IO FatIfaceModule
loadModuleExtraDecls hscEnv modl = do
  result <- trySynchronous (loadModuleExtraDeclsUnsafe hscEnv modl >>= evaluate)
  case result of
    Right outcome -> return outcome
    Left e -> do
      logger <- readLogger "tidepool.compiler.fat-iface"
      logTrace logger "module.exception"
        [("module", LogText (showSDocUnsafe (ppr modl))), ("detail", LogText (show e))]
      return (FatIfaceLoadFailureOutcome (show e))

-- HOME TYPE owners are already decoded in this compiler's NameCache. Their
-- captured input aliases do not authorize reopening any filesystem location.
readHomeInterface :: HscEnv -> Module -> IO (Either ExactInterfaceFailure ModIface)
readHomeInterface env owner = pure $ case lookupHpt (hsc_HPT env) (moduleName owner) of
  Just home | mi_module (hm_iface home) == owner -> Right (hm_iface home)
  _ -> Left (ExactInterfaceReadFailure "exact HOME interface is not installed")

-- | Read an exact installed package identity, including hidden modules.
-- HOME interfaces belong to their captured compiler owner and never enter
-- this filesystem route. Import visibility is not executable-body authority.
readPackageInterface :: HscEnv -> Module
  -> IO (Either ExactInterfaceFailure (ModIface, ModLocation))
readPackageInterface env owner
  | isHomeUnit (hsc_home_unit env) (moduleUnit owner) =
      pure (Left (ExactInterfaceReadFailure "package interface reader cannot consume HOME"))
  | otherwise = do
      let installed = mkModule (toUnitId (moduleUnit owner)) (moduleName owner)
      attempted <- trySynchronous $ findAndReadIface env
        (text "Tidepool exact defining interface") installed owner NotBoot
      case attempted of
        Left exception -> pure (Left
          (ExactInterfaceFinderFailure (displayException exception)))
        Right (Succeeded pair) -> pure (Right pair)
        Right (Failed failure) -> pure $ Left $ case failure of
          BadIfaceFile{} -> ExactInterfaceReadFailure
            (renderMissingInterfaceError failure)
          DynamicHashMismatchError{} -> ExactInterfaceReadFailure
            (renderMissingInterfaceError failure)
          FailedToLoadDynamicInterface{} -> ExactInterfaceReadFailure
            (renderMissingInterfaceError failure)
          _ -> ExactInterfaceFinderFailure (renderMissingInterfaceError failure)

-- Resolve once and decode exactly the captured bytes. The temporary decoder
-- path never replaces the defining location used by CorePrep and provenance.
readCapturedDefiningInterface :: HscEnv -> Module
  -> IO (Either ExactInterfaceFailure (ModIface, ModLocation, ArtifactBytes))
readCapturedDefiningInterface env owner
  | isHomeUnit (hsc_home_unit env) (moduleUnit owner) =
      pure (Left (ExactInterfaceReadFailure "captured package interface reader cannot consume HOME"))
  | otherwise = do
      attempted <- trySynchronous $ do
        found <- findExactModule (hsc_FC env) (initFinderOpts (hsc_dflags env))
          (fmap (initFinderOpts . homeUnitEnv_dflags) (hsc_HUG env))
          (hsc_units env) (hsc_home_unit_maybe env) (toUnitId <$> owner)
        case found of
          InstalledFound location _ -> do
            captured <- captureArtifactBytes <$> BS.readFile (ml_hi_file location)
            decoded <- Shared.withCapturedIface False (showSDocUnsafe (ppr owner))
              (artifactBytes captured) $ readIface (hsc_dflags env) (hsc_NC env) owner
            pure $ case decoded of
              Succeeded iface | mi_module iface == owner ->
                Right (iface, location, captured)
              Succeeded _ -> Left (ExactInterfaceReadFailure "captured defining interface owner differs")
              Failed failure -> Left (ExactInterfaceReadFailure (renderReadInterfaceError failure))
          _ -> pure (Left (ExactInterfaceFinderFailure "defining package interface does not resolve"))
      pure $ case attempted of
        Left failure -> Left (ExactInterfaceReadFailure (displayException failure))
        Right result -> result

loadModuleExtraDeclsUnsafe :: HscEnv -> Module -> IO FatIfaceModule
loadModuleExtraDeclsUnsafe hscEnv modl = do
  logger <- readLogger "tidepool.compiler.fat-iface"
  let doc = text "tidepool fat-iface lookup"
  -- HOME uses its installed owner; packages retain the defining-file route.
  ifaceResult <- if isHomeUnit (hsc_home_unit hscEnv) (moduleUnit modl)
    then readHomeInterface hscEnv modl
    else fmap (fmap fst) (readPackageInterface hscEnv modl)
  case ifaceResult of
    Left reason -> do
      logTrace logger "module.interface-read-refused"
        [ ("module", LogText (showSDocUnsafe (ppr modl)))
        , ("detail", LogText (renderExactInterfaceFailure reason)) ]
      return (FatIfaceLoadFailureOutcome (renderExactInterfaceFailure reason))
    Right iface ->
      case mi_extra_decls iface of
        Nothing -> do
          logTrace logger "module.extra-declarations-absent"
            [("module", LogText (showSDocUnsafe (ppr modl)))]
          return FatIfaceNoExtraDeclarations
        Just ifaceBinds -> do
          coreHash <- computeFingerprint putNameLiterally ifaceBinds
          let version = FatOriginalVersion modl (mi_iface_hash (mi_final_exts iface)) coreHash
          version `seq` pure ()
          coreBinds <- initIfaceCheck doc hscEnv $ do
            typeEnvRef <- liftIO $ newIORef emptyTypeEnv
            initIfaceLcl modl doc NotBoot $
              tcTopIfaceBindings typeEnvRef ifaceBinds
          logTrace logger "module.extra-declarations-loaded"
            [ ("module", LogText (showSDocUnsafe (ppr modl)))
            , ("bindings", LogInteger (fromIntegral (length coreBinds))) ]
          return (FatIfaceBindings (indexOriginalBindings modl version coreBinds))

renderExactInterfaceFailure :: ExactInterfaceFailure -> String
renderExactInterfaceFailure failure = case failure of
  ExactInterfaceFinderFailure reason -> reason
  ExactInterfaceReadFailure reason -> reason

-- | Every member of an authoritative Rec group has the same original ordinal.
bindingsToMap :: [CoreBind] -> Map.Map Name Int
bindingsToMap = foldl' addBind Map.empty . zip [0..]
  where
    addBind m (ordinal, NonRec binder _) = Map.insert (varName binder) ordinal m
    addBind m (ordinal, Rec pairs) = foldl' (\m' (binder, _) -> Map.insert (varName binder) ordinal m') m pairs

-- | The complete defining Core determines component membership. A live
-- finalized HOME owner and a decoded fat interface share that calculation,
-- while retaining distinct evidence for subsequent preparation.
data CoreOutline source = CoreOutline
  { outlineSource :: !source
  , outlineGroups :: !(IntMap.IntMap CoreBind)
  , outlineNames :: !(Map.Map Name Int)
  , outlineDependencies :: IntMap.IntMap [Int]
  , outlinePrivateDependencies :: IntMap.IntMap [Int]
  , outlineComponentOf :: !(IntMap.IntMap Int)
  , outlineComponents :: !(IntMap.IntMap (CoreComponent source))
  }

finalizedCoreOutline :: FinalizedModule -> CoreOutline FinalizedModule
finalizedCoreOutline original =
  let guts = finalizedTidyGuts original
  in indexOriginalBindings (cg_module guts) original (cg_binds guts)

-- Directed demand is smaller than the weak components needed by CorePrep.
-- Missing roots refuse the complete query, including mixed valid/absent roots.
selectCoreComponents :: CoreOutline source -> [Name] -> Maybe (Int,[CoreComponent source])
selectCoreComponents outline requested = do
  roots <- traverse (\name -> Map.lookup name (outlineNames outline)) requested
  anchors <- traverse (\ordinal -> IntMap.lookup ordinal (outlineComponentOf outline)) roots
  components <- traverse (\anchor -> IntMap.lookup anchor (outlineComponents outline))
    (IntSet.toAscList (IntSet.fromList anchors))
  let demanded = originalClosure (outlinePrivateDependencies outline) roots
  pure (IntSet.size demanded,components)

indexOriginalBindings :: Module -> source -> [CoreBind] -> CoreOutline source
indexOriginalBindings owner version coreBinds =
  CoreOutline version groups names dependencies privateDependencies componentOf components
  where
    groups = IntMap.fromList (zip [0..] coreBinds)
    names = bindingsToMap coreBinds
    allBinders = concatMap groupBinders coreBinds
    reserved = Set.fromList (map (Text.pack . occNameString . nameOccName . varName) allBinders)
    legacyDependencySets = IntMap.mapWithKey legacyPrivateDependencies groups
    legacyPrivateDependencies _ binding = Set.fromList
      [ dependency
      | rhs <- case binding of NonRec _ body -> [body]; Rec pairs -> map snd pairs
      , identifier <- nonDetEltsUniqSet (exprSomeFreeVars privateId rhs)
      , Just dependency <- [Map.lookup (varName identifier) names] ]
    privateId identifier = isId identifier && not (isExternalName (varName identifier))
    dependencies = IntMap.map Set.toAscList legacyDependencySets
    localDependencySets = privateOriginalDependencies owner groups
    privateDependencies = IntMap.map Set.toAscList localDependencySets
    rosters = map Set.toAscList $ Shared.privateComponents
      (Map.fromList (IntMap.toAscList localDependencySets))
    componentOrdinals = IntMap.fromList
      [ (ordinal, componentOrdinal)
      | roster@(componentOrdinal:_) <- rosters
      , ordinal <- roster ]
    componentOf = validateCrossComponentEdges localDependencySets componentOrdinals `seq` componentOrdinals
    components = IntMap.fromList
      [ (componentOrdinal, CoreComponent version roster
          (IntMap.restrictKeys groups (IntSet.fromList roster)) allBinders reserved)
      | roster@(componentOrdinal:_) <- rosters ]

-- | Private scope edges from actual original Ids. The result carries no Core
-- admission: callers still need the owning decoded original/version. Operation
-- Ids are reconstructed by IfaceToCore and lower directly to STG operations;
-- their internal Names do not denote a missing original top-level definition.
privateOriginalDependencies :: Module -> IntMap.IntMap CoreBind -> IntMap.IntMap (Set.Set Int)
privateOriginalDependencies owner groups = IntMap.map dependencies groups
  where
    census = foldl' (\known (identifier, ordinal) -> extendVarEnv known identifier ordinal) emptyVarEnv
      [(identifier, ordinal) | (ordinal, binding) <- IntMap.toAscList groups, identifier <- groupBinders binding]
    -- Fat Core also gives ordinary private tops GlobalIds with internal Names.
    -- Their edges still resolve through the complete defining binder census.
    needsOriginalScope identifier = isId identifier
      && not (isFCallId identifier || isJust (isPrimOpId_maybe identifier))
      && (isLocalId identifier || not (isExternalName (varName identifier)))
    dependencies binding = Set.fromList
      [ ordinal
      | rhs <- case binding of NonRec _ body -> [body]; Rec pairs -> map snd pairs
      , identifier <- nonDetEltsUniqSet (exprSomeFreeVars needsOriginalScope rhs)
      , let ordinal = case lookupVarEnv census identifier of
              Just found -> found
              Nothing -> error ("fat interface contains a private free Id outside its original binder census: owner="
                ++ showSDocUnsafe (ppr owner)
                ++ "; identifier=" ++ showSDocUnsafe (ppr identifier)
                ++ "; name=" ++ showSDocUnsafe (ppr (varName identifier))
                ++ "; local=" ++ show (isLocalId identifier)
                ++ "; external-name=" ++ show (isExternalName (varName identifier))
                ++ "; foreign-call=" ++ show (isFCallId identifier)
                ++ "; primop=" ++ show (isJust (isPrimOpId_maybe identifier))) ]

validateCrossComponentEdges
  :: IntMap.IntMap (Set.Set Int) -> IntMap.IntMap Int -> ()
validateCrossComponentEdges dependencies componentOf =
  IntMap.foldlWithKey' validateGroup () dependencies
  where
    validateGroup () ordinal targets = Set.foldl' (validateEdge ordinal) () targets
    validateEdge source () target =
      case (IntMap.lookup source componentOf, IntMap.lookup target componentOf) of
        (Just sourceComponent, Just targetComponent)
          | sourceComponent == targetComponent -> ()
          | otherwise -> error "fat interface private graph split an actual-local top reference"
        _ -> error "fat interface private graph omitted an original binder ordinal"

groupBinders :: CoreBind -> [Id]
groupBinders (NonRec identifier _) = [identifier]
groupBinders (Rec pairs) = map fst pairs

-- GHC exposes interface-read failures as a closed diagnostic type without an
-- Outputable instance. Keep the reason typed at the lookup boundary while
-- rendering each constructor without dropping its useful context.
renderMissingInterfaceError :: MissingInterfaceError -> String
renderMissingInterfaceError failure = case failure of
  BadSourceImport modl -> "bad source import: " ++ showSDocUnsafe (ppr modl)
  HomeModError _ location -> "home interface error at " ++ show location
  DynamicHashMismatchError modl location ->
    "dynamic hash mismatch for " ++ showSDocUnsafe (ppr modl) ++ " at " ++ show location
  CantFindErr{} -> "interface not found"
  BadIfaceFile readFailure -> "bad interface file: " ++ renderReadInterfaceError readFailure
  FailedToLoadDynamicInterface modl readFailure ->
    "failed to load dynamic interface for " ++ showSDocUnsafe (ppr modl)
      ++ ": " ++ renderReadInterfaceError readFailure

renderReadInterfaceError :: ReadInterfaceError -> String
renderReadInterfaceError failure = case failure of
  ExceptionOccurred path exception -> path ++ ": " ++ displayException exception
  HiModuleNameMismatchWarn path expected actual ->
    path ++ ": expected " ++ showSDocUnsafe (ppr expected)
      ++ ", found " ++ showSDocUnsafe (ppr actual)

-- | The defining context needed after an owner's interface has been read and
-- typechecked. Entry metadata comes from its declarations, independently of
-- the Ids reconstructed by the optional fat Core decoder.
sameOwnerInterfaceContext :: OwnerInterfaceContext -> OwnerInterfaceContext -> Bool
sameOwnerInterfaceContext first second =
  ownerInterfaceIdentity first == ownerInterfaceIdentity second
    && ownerInterfaceVersion first == ownerInterfaceVersion second

ownerInterfaceMatchesOriginal :: OwnerInterfaceContext -> FatOriginalVersion -> Bool
ownerInterfaceMatchesOriginal context (FatOriginalVersion owner interface core) =
  ownerInterfaceVersion context == (owner,interface)
    && case ownerInterfaceBytes context of
      Nothing -> True
      Just _ -> ownerInterfaceCapturedCore context == Just core

-- | Daemon-lifetime cache of an owner module's already-read-and-typechecked
-- defining context: the 'ModLocation' 'readPackageInterface' resolved it at,
-- and the type constructors and defining entry Ids 'typecheckIface' produced. Recovered-body
-- preparation ('Tidepool.PreparedStg.prepareRecoveredBodies') reads and
-- typechecks an owner's interface at most once per cache lifetime; only
-- successful outcomes are cached; a failure is retried on the next lookup
-- rather than pinned, since the interface read may simply not have been
-- attempted with the right toolchain state yet.
newtype OwnerInterfaceCache =
  OwnerInterfaceCache (MVar (Map.Map Module OwnerInterfaceContext))

newtype OwnerInterfaceSnapshot = OwnerInterfaceSnapshot (Map.Map Module OwnerInterfaceContext)

mergeOwnerInterfaceSnapshots :: OwnerInterfaceSnapshot -> OwnerInterfaceSnapshot -> OwnerInterfaceSnapshot
mergeOwnerInterfaceSnapshots (OwnerInterfaceSnapshot earlier) (OwnerInterfaceSnapshot later) =
  OwnerInterfaceSnapshot (Map.union earlier later)

freezeOwnerInterfaceCache :: OwnerInterfaceCache -> IO OwnerInterfaceSnapshot
freezeOwnerInterfaceCache (OwnerInterfaceCache ref) = OwnerInterfaceSnapshot <$> readMVar ref

thawOwnerInterfaceCache :: OwnerInterfaceSnapshot -> IO OwnerInterfaceCache
thawOwnerInterfaceCache (OwnerInterfaceSnapshot entries) = OwnerInterfaceCache <$> newMVar entries

selectOwnerInterfaceSnapshot :: (Module -> Bool) -> OwnerInterfaceSnapshot -> OwnerInterfaceSnapshot
selectOwnerInterfaceSnapshot keep (OwnerInterfaceSnapshot entries) =
  OwnerInterfaceSnapshot (Map.filterWithKey (\owner _ -> keep owner) entries)

restrictOwnerInterfaceSnapshot :: Set.Set Module -> OwnerInterfaceSnapshot -> OwnerInterfaceSnapshot
restrictOwnerInterfaceSnapshot owners (OwnerInterfaceSnapshot entries) =
  OwnerInterfaceSnapshot (Map.restrictKeys entries owners)

lookupOwnerInterfaceSnapshot :: OwnerInterfaceSnapshot -> Module -> Maybe OwnerInterfaceContext
lookupOwnerInterfaceSnapshot (OwnerInterfaceSnapshot entries) owner = Map.lookup owner entries

newOwnerInterfaceCache :: IO OwnerInterfaceCache
newOwnerInterfaceCache = OwnerInterfaceCache <$> newMVar Map.empty

-- | Copy the already-read owner contexts into an independent cache.
copyOwnerInterfaceCache :: OwnerInterfaceCache -> IO OwnerInterfaceCache
copyOwnerInterfaceCache (OwnerInterfaceCache cacheRef) =
  OwnerInterfaceCache <$> (readMVar cacheRef >>= newMVar)

-- | Completed defining contexts are selected before their maps are combined.
-- Earlier sources win a selected duplicate owner.
mergeOwnerInterfaceCaches :: [(OwnerInterfaceCache, Module -> Bool)] -> IO OwnerInterfaceCache
mergeOwnerInterfaceCaches sources = do
  selected <- mapM (\(OwnerInterfaceCache ref, keep) ->
    Map.filterWithKey (\owner _ -> keep owner) <$> readMVar ref) sources
  OwnerInterfaceCache <$> newMVar (Map.unions selected)

selectOwnerInterfaceCaches :: [(OwnerInterfaceCache, Set.Set Module)] -> IO OwnerInterfaceCache
selectOwnerInterfaceCaches sources = do
  selected <- mapM (\(OwnerInterfaceCache ref, owners) -> do
    entries <- readMVar ref
    pure (Map.fromAscList [(owner, value) | owner <- Set.toAscList owners
      , Just value <- [Map.lookup owner entries]])) sources
  OwnerInterfaceCache <$> newMVar (Map.unions selected)

lookupOwnerInterface :: OwnerInterfaceCache -> Module
  -> IO (Maybe OwnerInterfaceContext)
lookupOwnerInterface (OwnerInterfaceCache cacheRef) owner =
  Map.lookup owner <$> readMVar cacheRef

ownerInterfaceBytes :: OwnerInterfaceContext -> Maybe ArtifactBytes
ownerInterfaceBytes context = do
  CapturedPackage _ _ body _ <- ownerInterfacePackage context
  pure body

-- Equal spellings or interface bytes in a different NameCache cannot
-- authenticate the compiler Names in this index.
lookupOwnerPackageCatalog :: HscEnv -> OwnerInterfaceCache -> Module -> FilePath -> String
  -> IO (Maybe PackageDeclarationCatalog)
lookupOwnerPackageCatalog env cache owner path seal = do
  previous <- lookupOwnerInterface cache owner
  pure $ do
    context <- previous
    CapturedPackage prefix names body catalog <- ownerInterfacePackage context
    let current = hsc_NC env
    if prefix == nsUniqChar current && names == nsNames current
        && fst (ownerInterfaceVersion context) == owner
        && ml_hi_file (ownerInterfaceLocation context) == path && artifactSha256 body == seal
      then Just catalog else Nothing

cacheOwnerInterface :: OwnerInterfaceCache -> Module
  -> OwnerInterfaceContext -> IO ()
cacheOwnerInterface (OwnerInterfaceCache cacheRef) owner value =
  modifyMVar_ cacheRef (pure . Map.insert owner value)

-- | Drop every cached owner whose 'Module' key matches the given predicate.
-- See 'evictFatIfaceMatching': the same request-boundary invalidation
-- applies here, for the same reason (a target or @Tidepool.Session.*@
-- module's @.hi@ file can change between requests).
evictOwnerInterfaceMatching :: OwnerInterfaceCache -> (Module -> Bool) -> IO ()
evictOwnerInterfaceMatching (OwnerInterfaceCache cacheRef) stale =
  modifyMVar_ cacheRef (pure . Map.filterWithKey (\owner _ -> not (stale owner)))
