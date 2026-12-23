-- | Extract Core bindings from "fat" interface files (.hi compiled with
-- -fwrite-if-simplified-core). These contain mi_extra_decls: the full
-- post-optimization Core for ALL bindings including workers, loop-breakers,
-- and internal helpers that don't get normal unfoldings.
--
-- HOME reads consume the installed interface owner. Package reads bypass the
-- PIT (Package Interface Table), which replaces mi_extra_decls with a panic
-- thunk; package loadSysInterface therefore cannot supply defining bodies.
module Tidepool.FatIface
  ( FatIfaceCache, newFatIfaceCache, evictFatIfaceMatching
  , FatIfaceSnapshot, mergeFatIfaceSnapshots, freezeFatIfaceCache, thawFatIfaceCache, selectFatIfaceSnapshot, restrictFatIfaceSnapshot
  , OwnerInterfaceSnapshot, mergeOwnerInterfaceSnapshots, freezeOwnerInterfaceCache, thawOwnerInterfaceCache, selectOwnerInterfaceSnapshot, restrictOwnerInterfaceSnapshot, lookupOwnerInterfaceSnapshot
  , FatIfaceLookup(..), FatIfaceMissing(..), lookupFatIfaceExact, lookupFatIfaceBodies
  , FatOriginalVersion, fatOriginalOwner, fatOriginalFingerprints
  , CoreOutline, CoreComponent, finalizedCoreOutline, coreComponentForName, allCoreComponents, selectCoreComponents
  , FatIfaceComponent, fatComponentVersion, fatComponentOrdinals
  , fatComponentBindings, fatComponentAllBinders, fatComponentOrdinal, fatComponentReservedSpellings
  , FatIfaceSelection, fatSelectionVersion, fatSelectionComponents
  , fatSelectionDemandedGroupCount, fatSelectionPreparedGroupCount
  , FatIfaceComponentLookup(..), lookupFatIfaceComponents
  , PrivateGraph, privateOriginalGraph, privateOriginalDependencies
  , ExactInterfaceFailure(..), readHomeInterface, readPackageInterface, findPackageInterfaceFile, readCapturedDefiningInterface
  , OwnerInterfaceContext, ownerInterfaceModIface, ownerInterfaceLocation, ownerInterfaceBytes, ownerInterfaceTyCons, ownerInterfaceEntries
  , sameOwnerInterfaceContext, ownerInterfaceMatchesOriginal, OwnerInterfaceCache, newOwnerInterfaceCache
  , lookupOwnerInterface
  , cacheOwnerInterface, evictOwnerInterfaceMatching
  , lookupOwnerPackageCatalog, PackageDeclarationCatalog(..), packageDeclarationCatalog, packageWiredGlobals
  ) where

import GHC.Core (CoreBind, Bind(..))
import GHC.Core.FVs (exprSomeFreeVars)
import GHC.Core.TyCon (TyCon)
import GHC.Driver.Env (HscEnv, hsc_NC, hsc_dflags, hsc_FC, hsc_HUG, hsc_units, hsc_home_unit_maybe, hsc_home_unit, hsc_HPT)
import GHC.Types.Name (Name, nameModule_maybe, isExternalName, nameOccName, nameUnique)
import GHC.Types.Name.Occurrence (occNameString)
import qualified Data.Text as Text
import GHC.Types.Var (Id, isId, isLocalId)
import GHC.Types.Id (isFCallId, isPrimOpId_maybe)
import Data.Maybe (isJust)
import GHC.Types.Var (varName)
import GHC.Types.Unique.Set (nonDetEltsUniqSet)
import GHC.Types.Var.Env (VarEnv, emptyVarEnv, extendVarEnv, lookupVarEnv, lookupVarEnv_Directly)
import GHC.Unit.Types (Module, moduleUnit, moduleName, mkModule, toUnitId)
import GHC.Unit.Module.ModGuts (CgGuts(..))
import Tidepool.NameCacheIdentity (nameCacheIdentity)
import Tidepool.FinalizedModule (FinalizedModule, finalizedTidyGuts)
import GHC.Unit.Module.ModIface (ModIface, mi_module, mi_extra_decls, mi_iface_hash, mi_final_exts)
import GHC.Utils.Fingerprint (Fingerprint)
import GHC.Utils.Outputable (showSDocUnsafe, ppr, text)

import GHC.Driver.Config.Finder (initFinderOpts)
import GHC.Builtin.Names (gHC_PRIM)
import GHC.Unit.Module (installedModuleEq)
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
import Data.List.NonEmpty (NonEmpty(..))
import qualified Data.List.NonEmpty as NonEmpty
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
  , componentOrdinals :: !(NonEmpty Int)
  , fatComponentBindings :: !(IntMap.IntMap CoreBind)
  , fatComponentAllBinders :: ![Id]
  -- Shared by every component. Only forcing a private spelling needs this
  -- census, and it must include siblings outside the current selection.
  , fatComponentReservedSpellings :: Set.Set Text.Text
  }

fatComponentOrdinals :: CoreComponent source -> [Int]
fatComponentOrdinals = NonEmpty.toList . componentOrdinals

fatComponentOrdinal :: CoreComponent source -> Int
fatComponentOrdinal = NonEmpty.head . componentOrdinals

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
    FatIfaceBindings outline -> case traverse (originalOrdinal outline) requested of
      Nothing -> FatIfaceMissing BindingAbsent
      Just roots ->
        -- The ordinal index already defines original order. Visit only the
        -- selected closure, even for a singleton in a large package module.
        case traverse (\ordinal -> IntMap.lookup ordinal (outlineGroups outline))
            (IntSet.toAscList (originalClosure (outlineGraph outline) roots)) of
          Just bodies -> FatIfaceFound bodies
          Nothing -> FatIfaceLoadFailure owner "selected ordinal missing from original binding index"
    FatIfaceNoExtraDeclarations -> FatIfaceMissing NoExtraDeclarations
    FatIfaceLoadFailureOutcome reason -> FatIfaceLoadFailure owner reason

originalClosure :: PrivateGraph -> [Int] -> IntSet.IntSet
originalClosure graph = close IntSet.empty
  where
    close seen [] = seen
    close seen (ordinal : pending)
      | ordinal `IntSet.member` seen = close seen pending
      | otherwise = close (IntSet.insert ordinal seen)
          (Set.foldr (:) pending (IntMap.findWithDefault Set.empty ordinal (privateOriginalDependencies graph)))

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
  FatIfaceSnapshot (Shared.unionCompletedLoads earlier later)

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

-- GHC.Prim supplies a static ModIface but its ModLocation is deliberately
-- absent. Keep physical package reads and witnesses on this stricter route.
findPackageInterfaceFile :: HscEnv -> Module -> IO (Either ExactInterfaceFailure ModLocation)
findPackageInterfaceFile env owner
  | isHomeUnit (hsc_home_unit env) (moduleUnit owner) =
      pure (Left (ExactInterfaceReadFailure "package root refers to the home unit"))
  | installedModuleEq installed gHC_PRIM =
      pure (Left (ExactInterfaceFinderFailure "GHC.Prim has no installed interface file"))
  | otherwise = do
      found <- findExactModule (hsc_FC env) (initFinderOpts (hsc_dflags env))
        (fmap (initFinderOpts . homeUnitEnv_dflags) (hsc_HUG env))
        (hsc_units env) (hsc_home_unit_maybe env) installed
      pure $ case found of
        InstalledFound location selected | selected == installed -> Right location
        _ -> Left (ExactInterfaceFinderFailure "package interface does not resolve in the matched compiler")
  where installed = toUnitId <$> owner

-- Resolve once and decode exactly the captured bytes. The temporary decoder
-- path never replaces the defining location used by CorePrep and provenance.
readCapturedDefiningInterface :: HscEnv -> Module
  -> IO (Either ExactInterfaceFailure (ModIface, ModLocation, ArtifactBytes))
readCapturedDefiningInterface env owner = do
  attempted <- trySynchronous $ findPackageInterfaceFile env owner >>= \case
    Left failure -> pure (Left failure)
    Right location -> do
      captured <- captureArtifactBytes <$> BS.readFile (ml_hi_file location)
      decoded <- Shared.withCapturedIface False (showSDocUnsafe (ppr owner))
        (artifactBytes captured) $ readIface (hsc_dflags env) (hsc_NC env) owner
      pure $ case decoded of
        Succeeded iface | mi_module iface == owner ->
          Right (iface, location, captured)
        Succeeded _ -> Left (ExactInterfaceReadFailure "captured defining interface owner differs")
        Failed failure -> Left (ExactInterfaceReadFailure (renderReadInterfaceError failure))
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

-- | The complete defining Core determines component membership. A live
-- finalized HOME owner and a decoded fat interface share that calculation,
-- while retaining distinct evidence for subsequent preparation.
data CoreOutline source = CoreOutline
  { outlineSource :: !source
  , outlineGroups :: !(IntMap.IntMap CoreBind)
  , outlineGraph :: !PrivateGraph
  , outlineComponentOf :: !(IntMap.IntMap (CoreComponent source))
  }

finalizedCoreOutline :: FinalizedModule -> CoreOutline FinalizedModule
finalizedCoreOutline original =
  let guts = finalizedTidyGuts original
  in indexOriginalBindings (cg_module guts) original (cg_binds guts)

-- The recorded Names and the actual Ids in Core edges use the same GHC
-- Unique in this original. It never enters a durable coordinate.
originalOrdinal :: CoreOutline source -> Name -> Maybe Int
originalOrdinal outline = lookupVarEnv_Directly (graphBinders (outlineGraph outline)) . nameUnique

coreComponentForName :: CoreOutline source -> Name -> Maybe (CoreComponent source)
coreComponentForName outline name = do
  ordinal <- originalOrdinal outline name
  IntMap.lookup ordinal (outlineComponentOf outline)

-- Every component has exactly one minimum ordinal in the checked graph.
-- Include components with no external binder, even in an unexported module.
allCoreComponents :: CoreOutline source -> [CoreComponent source]
allCoreComponents outline =
  [component | (ordinal,component) <- IntMap.toAscList (outlineComponentOf outline)
             , fatComponentOrdinal component == ordinal]

-- Directed demand is smaller than the weak components needed by CorePrep.
-- Missing roots refuse the complete query, including mixed valid/absent roots.
selectCoreComponents :: CoreOutline source -> [Name] -> Maybe (Int,[CoreComponent source])
selectCoreComponents outline requested = do
  roots <- traverse (originalOrdinal outline) requested
  selected <- traverse (\ordinal -> IntMap.lookup ordinal (outlineComponentOf outline)) roots
  let demanded = originalClosure (outlineGraph outline) roots
      components = IntMap.fromList [(fatComponentOrdinal part,part) | part <- selected]
  pure (IntSet.size demanded,IntMap.elems components)

indexOriginalBindings :: Module -> source -> [CoreBind] -> CoreOutline source
indexOriginalBindings owner version coreBinds =
  CoreOutline version groups graph checked
  where
    groups = IntMap.fromDistinctAscList (zip [0..] coreBinds)
    graph = privateOriginalGraph owner groups
    allBinders = concatMap groupBinders coreBinds
    reserved = Set.fromList (map (Text.pack . occNameString . nameOccName . varName) allBinders)
    -- Exact recovery takes a directed closure. CorePrep needs the enclosing
    -- weak components. Both consume the same checked graph of private edges.
    dependencies = privateOriginalDependencies graph
    rosters = Shared.privateComponents (Map.fromDistinctAscList (IntMap.toAscList dependencies))
    componentOf = IntMap.fromList
      [ (ordinal,part)
      | roster <- rosters
      , members@(anchor:rest) <- [Set.toAscList roster]
      , let part = CoreComponent version (anchor :| rest)
              (IntMap.restrictKeys groups (IntSet.fromDistinctAscList members)) allBinders reserved
      , ordinal <- members ]
    checked = validateCrossComponentEdges dependencies componentOf `seq` componentOf

-- The original Id census and private edge relation are issued together.
-- This index carries no admission. Selection still needs its original owner.
data PrivateGraph = PrivateGraph
  { graphBinders :: !(VarEnv Int)
  , privateOriginalDependencies :: !(IntMap.IntMap (Set.Set Int))
  }

privateOriginalGraph :: Module -> IntMap.IntMap CoreBind -> PrivateGraph
privateOriginalGraph owner groups = PrivateGraph census (IntMap.map dependencies groups)
  where
    -- Every member of an authoritative Rec group has the same ordinal.
    census = IntMap.foldlWithKey' addGroup emptyVarEnv groups
    addGroup known ordinal binding =
      foldl' (\index binder -> extendVarEnv index binder ordinal) known (groupBinders binding)

    -- IfaceToCore reconstructs operation Ids without a defining Core body.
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
  :: IntMap.IntMap (Set.Set Int) -> IntMap.IntMap (CoreComponent source) -> ()
validateCrossComponentEdges dependencies componentOf =
  IntMap.foldlWithKey' validateGroup () dependencies
  where
    validateGroup () ordinal targets = Set.foldl' (validateEdge ordinal) () targets
    validateEdge source () target =
      case (IntMap.lookup source componentOf, IntMap.lookup target componentOf) of
        (Just sourceComponent, Just targetComponent)
          | fatComponentOrdinal sourceComponent == fatComponentOrdinal targetComponent -> ()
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

lookupOwnerInterface :: OwnerInterfaceCache -> Module
  -> IO (Maybe OwnerInterfaceContext)
lookupOwnerInterface (OwnerInterfaceCache cacheRef) owner =
  Map.lookup owner <$> readMVar cacheRef

ownerInterfaceBytes :: OwnerInterfaceContext -> Maybe ArtifactBytes
ownerInterfaceBytes context = do
  CapturedPackage _ body _ <- ownerInterfacePackage context
  pure body

-- Equal spellings or interface bytes in a different NameCache cannot
-- authenticate the compiler Names in this index.
lookupOwnerPackageCatalog :: HscEnv -> OwnerInterfaceCache -> Module -> FilePath -> String
  -> IO (Maybe PackageDeclarationCatalog)
lookupOwnerPackageCatalog env cache owner path seal = do
  previous <- lookupOwnerInterface cache owner
  pure $ do
    context <- previous
    CapturedPackage issuer body catalog <- ownerInterfacePackage context
    if issuer == nameCacheIdentity (hsc_NC env)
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
