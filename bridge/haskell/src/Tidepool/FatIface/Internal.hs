-- | Per-key loading shared by a defining interface's immutable outcomes.
-- This module owns completion only; it cannot issue executable Core authority.
module Tidepool.FatIface.Internal
  ( LoadCache, newLoadCache, copyLoadCache, mergeLoadCaches, selectLoadCaches
  , CompletedLoads, freezeLoadCache, thawLoadCache, selectCompletedLoads, restrictCompletedLoads, mergeCompletedLoads
  , evictLoadCache, lookupLoadCache, lookupCompletedLoadCache, adjustCompletedLoad, mergeLoadCachesWith
  , Entry, loadingEntry, lookupSharedLoad
  , privateComponents, withCapturedIface
  , OwnerInterfaceContext(..), issueOwnerInterfaceContext
  , CapturedPackage(..), PackageDeclarationCatalog(..), packageDeclarationCatalog, packageWiredGlobals
  ) where

import Data.Unique (Unique, newUnique)
import GHC.Core.TyCon (TyCon)
import GHC.Types.Name (Name, getName, nameModule_maybe, nameOccName, wiredInNameTyThing_maybe)
import GHC.Types.Name.Cache (NameCache(..), OrigNameCache)
import GHC.Types.Name.Occurrence (OccName, isVarOcc)
import GHC.Types.Avail (availNames)
import GHC.Types.TyThing (TyThing(..), implicitTyThings)
import GHC.Iface.Syntax (IfaceDecl(..), ifaceDeclImplicitBndrs)
import GHC.Types.Var (Id)
import GHC.Unit.Types (Module)
import GHC.Unit.Module.ModIface (ModIface, mi_module, mi_decls, mi_exports, mi_iface_hash, mi_final_exts, mi_extra_decls, set_mi_extra_decls)
import GHC.Iface.Recomp.Binary (computeFingerprint, putNameLiterally)
import GHC.Unit.Module.Location (ModLocation)
import GHC.Utils.Fingerprint (Fingerprint)

import Control.Concurrent.MVar
  (MVar, modifyMVar, modifyMVar_, newEmptyMVar, newMVar, putMVar, readMVar, withMVar)
import Control.Exception (SomeException, bracket, evaluate, mask, throwIO, try, uninterruptibleMask_)
import Control.Monad (unless)
import qualified Data.ByteString as BS
import System.Directory (getTemporaryDirectory, removeFile)
import System.IO (openBinaryTempFile, hIsClosed, hClose)
import Tidepool.Timing (emitCount)
import Tidepool.ArtifactBytes (ArtifactBytes)
import qualified Data.Map.Strict as Map
import qualified Data.Map.Lazy as LazyMap
import qualified Data.Set as Set

-- The issuer token follows this immutable context through cache copies and
-- selections. Its interface identity binds the declaring entries independently
-- of the optional executable Core version.
data OwnerInterfaceContext = OwnerInterfaceContext
  { ownerInterfaceIdentity :: !Unique
  , ownerInterfaceVersion :: !(Module, Fingerprint)
  , ownerInterfaceModIface :: ModIface
  , ownerInterfaceLocation :: ModLocation
  , ownerInterfacePackage :: !(Maybe CapturedPackage)
  , ownerInterfaceCapturedCore :: Maybe Fingerprint
  , ownerInterfaceTyCons :: [TyCon]
  , ownerInterfaceEntries :: Map.Map Name Id
  }

-- The immutable declaring interface owns its lazy index. It shares the
-- stripped declaration view, never the extra Core or a consuming HscEnv.
data CapturedPackage = CapturedPackage !Char !(MVar OrigNameCache) !ArtifactBytes PackageDeclarationCatalog

data PackageDeclarationCatalog = PackageDeclarationCatalog
  { catalogOwner :: Module
  , catalogParents :: Map.Map OccName [Name]
  , catalogWiredGlobals :: Map.Map OccName (Map.Map Name TyThing)
  }

-- The captured interface owns canonical parent Names and wired exports. Index
-- their occurrences once; loading a demanded parent still uses GHC's interface
-- loader and never reconstructs a Name from its spelling.
packageDeclarationCatalog :: Module -> ModIface -> PackageDeclarationCatalog
packageDeclarationCatalog owner iface = PackageDeclarationCatalog owner parents wired
  where
    owned name = nameModule_maybe name == Just owner
    parents = Map.fromListWith (flip (++))
      [ (occurrence, [ifName declaration])
      | (_, declaration) <- mi_decls iface
      , owned (ifName declaration)
      , occurrence <- Set.toAscList (Set.fromList
          (nameOccName (ifName declaration) : ifaceDeclImplicitBndrs declaration))
      , isVarOcc occurrence ]
    wired = Map.fromListWith Map.union
      [ (nameOccName name, Map.singleton name thing)
      | (name, thing) <- packageWiredGlobals owner iface ]

packageWiredGlobals :: Module -> ModIface -> [(Name, TyThing)]
packageWiredGlobals owner iface =
  [ (name, thing)
  | available <- mi_exports iface, exported <- availNames available
  , owned exported
  , parent <- maybe [] pure (wiredInNameTyThing_maybe exported)
  , thing@(AnId _) <- parent : implicitTyThings parent
  , let name = getName thing
  , owned name, isVarOcc (nameOccName name) ]
  where
    owned name = nameModule_maybe name == Just owner

-- Typechecking can retain its input through lazy declarations. Give it the
-- same interface as the cache and fingerprint package Core on the original.
issueOwnerInterfaceContext :: ModIface -> ModLocation -> Maybe (NameCache, ArtifactBytes)
  -> (ModIface -> IO ([TyCon], Map.Map Name Id)) -> IO OwnerInterfaceContext
issueOwnerInterfaceContext iface location capturedBytes loadDetails = do
  defining <- case capturedBytes of
    Nothing -> pure iface
    Just _ -> evaluate (set_mi_extra_decls Nothing iface)
  (tycons, entries) <- loadDetails defining
  core <- case capturedBytes of
    Nothing -> pure Nothing
    Just _ -> traverse (computeFingerprint putNameLiterally) (mi_extra_decls iface)
  identity <- newUnique
  let version = (mi_module defining, mi_iface_hash (mi_final_exts defining))
      package = case capturedBytes of
        Nothing -> Nothing
        Just (names,body) -> Just $! CapturedPackage (nsUniqChar names) (nsNames names) body
          (packageDeclarationCatalog (mi_module defining) defining)
  pure (OwnerInterfaceContext identity version defining location package core tycons entries)

data Entry value = Cached value | Loading (MVar (Maybe value))
data Selection value = UseCached value | AwaitLoad (MVar (Maybe value)) | StartLoad (MVar (Maybe value))
newtype LoadCache key value = LoadCache (MVar (Map.Map key (Entry value)))

-- Persistent completion owns values, never loading cells or a mutable cache map.
newtype CompletedLoads key value = CompletedLoads (Map.Map key value)

freezeLoadCache :: LoadCache key value -> IO (CompletedLoads key value)
freezeLoadCache (LoadCache ref) = do
  source <- readMVar ref
  let selected = LazyMap.mapMaybe completed source
  _ <- evaluate (Map.size selected)
  pure (CompletedLoads selected)
  where
    completed (Cached value) = Just value
    completed (Loading _) = Nothing

thawLoadCache :: CompletedLoads key value -> IO (LoadCache key value)
thawLoadCache (CompletedLoads entries) = LoadCache <$> newMVar (Map.map Cached entries)

mergeCompletedLoads :: Ord key => (value -> value -> value)
  -> CompletedLoads key value -> CompletedLoads key value -> CompletedLoads key value
mergeCompletedLoads choose (CompletedLoads earlier) (CompletedLoads later) =
  CompletedLoads (Map.unionWith choose earlier later)

selectCompletedLoads :: (key -> value -> Bool) -> CompletedLoads key value -> CompletedLoads key value
selectCompletedLoads keep (CompletedLoads entries) = CompletedLoads (Map.filterWithKey keep entries)

restrictCompletedLoads :: Ord key => Set.Set key -> CompletedLoads key value -> CompletedLoads key value
restrictCompletedLoads keys (CompletedLoads entries) = CompletedLoads (Map.restrictKeys entries keys)

-- | A read-only completed lookup. In-flight entries are deliberately absent;
-- this never waits for or assumes ownership of another loader's completion.
lookupCompletedLoadCache :: Ord key => LoadCache key value -> key -> IO (Maybe value)
lookupCompletedLoadCache (LoadCache ref) key = withMVar ref $ \entries ->
  pure $ case Map.lookup key entries of
    Just (Cached value) -> Just value
    _ -> Nothing

-- Only an already completed value may acquire additional immutable evidence.
-- Never insert an evicted key or settle a concurrent loader.
adjustCompletedLoad :: Ord key => LoadCache key value -> key -> (value -> value) -> IO ()
adjustCompletedLoad (LoadCache ref) key revise = modifyMVar_ ref $ \entries ->
  case Map.lookup key entries of
    Just (Cached old) -> evaluate (Map.insert key (Cached $! revise old) entries)
    _ -> pure entries

-- | Canonical weakly connected components for a directed adjacency map.
-- Vertices are the map keys; references outside that census are ignored here
-- and must be rejected by the caller that owns the source graph.
privateComponents :: Map.Map Int (Set.Set Int) -> [Set.Set Int]
privateComponents adjacency = collect (Map.keysSet adjacency) []
  where
    undirected = Map.foldlWithKey' addOutgoing
      (Map.map (const Set.empty) adjacency) adjacency
    addOutgoing graph source targets = Set.foldl' (addEdge source) graph targets
    addEdge source graph target
      | Map.member target adjacency = Map.adjust (Set.insert target) source
          (Map.adjust (Set.insert source) target graph)
      | otherwise = graph
    collect remaining components = case Set.minView remaining of
      Nothing -> reverse components
      Just (seed, _) ->
        let component = flood Set.empty [seed]
        in collect (remaining `Set.difference` component) (component : components)
    flood seen [] = seen
    flood seen (vertex : pending)
      | vertex `Set.member` seen = flood seen pending
      | otherwise = flood (Set.insert vertex seen)
          (Set.toAscList (Map.findWithDefault Set.empty vertex undirected) ++ pending)

newLoadCache :: IO (LoadCache key value)
newLoadCache = LoadCache <$> newMVar Map.empty

-- | A failed attempt cannot transfer unfinished additions into a completed
-- context. Copies share immutable completed values but own their map.
copyLoadCache :: LoadCache key value -> IO (LoadCache key value)
copyLoadCache (LoadCache ref) = do
  entries <- readMVar ref
  LoadCache <$> newMVar (completedEntries (const True) entries)

-- | Select completed entries from each source before combining them. Earlier
-- sources win duplicate keys; in-flight ownership is never transferred.
mergeLoadCaches :: Ord key => [(LoadCache key value, key -> Bool)] -> IO (LoadCache key value)
mergeLoadCaches = mergeLoadCachesWith const

mergeLoadCachesWith :: Ord key => (value -> value -> value)
  -> [(LoadCache key value, key -> Bool)] -> IO (LoadCache key value)
mergeLoadCachesWith combine sources = do
  selected <- mapM (\(LoadCache ref, keep) -> completedEntries keep <$> readMVar ref) sources
  LoadCache <$> newMVar (Map.unionsWith merge selected)
  where
    merge (Cached left) (Cached right) = Cached $! combine left right
    merge earlier _ = earlier

-- | Resolve only the requested keys. Historical maps may contain many other
-- owners; selection neither visits their entries nor transfers loading cells.
selectLoadCaches :: Ord key => [(LoadCache key value, Set.Set key)] -> IO (LoadCache key value)
selectLoadCaches sources = do
  selected <- mapM (\(LoadCache ref, keys) -> do
    entries <- readMVar ref
    pure (Map.fromAscList
      [(key, Cached value) | key <- Set.toAscList keys
        , Just (Cached value) <- [Map.lookup key entries]])) sources
  LoadCache <$> newMVar (Map.unions selected)

completedEntries :: (key -> Bool) -> Map.Map key (Entry value) -> Map.Map key (Entry value)
completedEntries keep = Map.mapMaybeWithKey completed
  where
    completed key (Cached value) | keep key = Just (Cached value)
    completed _ _ = Nothing

evictLoadCache :: LoadCache key value -> (key -> Bool) -> IO ()
evictLoadCache (LoadCache ref) stale =
  modifyMVar_ ref (pure . Map.filterWithKey (\key _ -> not (stale key)))

-- | The map lock is held only for selection and publication. Losing the
-- winning loader removes its own generation and wakes every waiter to retry;
-- an evicted generation still settles its existing callers, but cannot replace
-- a newer generation. Cacheable failure values remain distinct from cancellation.
lookupLoadCache :: Ord key => LoadCache key value -> key -> IO value -> IO value
lookupLoadCache (LoadCache ref) key load =
  snd <$> lookupSharedLoad ref id const (\_ _ -> True) key load

loadingEntry :: Entry value -> Bool
loadingEntry (Loading _) = True
loadingEntry (Cached _) = False

-- A decoder selects its map by the issuing NameCache and can change the
-- retention policy while a load runs. Both decisions belong to the map
-- owner. Recheck retention on settlement and still deliver the immutable
-- value to attached readers. Only the winning caller reports a miss.
lookupSharedLoad :: Ord key => MVar state
  -> (state -> Map.Map key (Entry value))
  -> (Map.Map key (Entry value) -> state -> state)
  -> (state -> value -> Bool)
  -> key -> IO value -> IO (Bool,value)
lookupSharedLoad ref select replace retain key load = mask $ \restore -> do
  selected <- modifyMVar ref $ \state -> case Map.lookup key (select state) of
    Just (Cached value) -> pure (state, UseCached value)
    Just (Loading completion) -> pure (state, AwaitLoad completion)
    Nothing -> do
      completion <- newEmptyMVar
      next <- evaluate (replace (Map.insert key (Loading completion) (select state)) state)
      pure (next, StartLoad completion)
  case selected of
    UseCached value -> pure (True,value)
    AwaitLoad completion -> do
      settled <- restore (readMVar completion)
      case settled of
        Nothing -> restore (lookupSharedLoad ref select replace retain key load)
        Just value -> pure (True,value)
    StartLoad completion -> do
      let settle result = uninterruptibleMask_ $ do
            modifyMVar_ ref $ \state -> do
              let entries = select state
              case Map.lookup key entries of
                Just (Loading current) | current == completion -> do
                  let next = case result of
                        Just value | retain state value -> Map.insert key (Cached value) entries
                        _ -> Map.delete key entries
                  evaluate (replace next state)
                _ -> pure state
            putMVar completion result
      loaded <- try (restore load)
      case loaded of
        Left exception -> settle Nothing >> throwIO (exception :: SomeException)
        Right value -> settle (Just value) >> pure (False,value)

withCapturedIface :: Bool -> String -> BS.ByteString -> (FilePath -> IO a) -> IO a
withCapturedIface timing owner bytes consume = do
  directory <- getTemporaryDirectory
  bracket (openBinaryTempFile directory "tidepool-exact-iface.hi")
    (\(path, handle) -> do
      closed <- hIsClosed handle
      unless closed (hClose handle)
      removeFile path)
    (\(path, handle) -> do
      BS.hPut handle bytes
      emitCount timing ("exact_iface_capture_write_bytes." ++ owner) (fromIntegral (BS.length bytes))
      hClose handle
      consume path)
