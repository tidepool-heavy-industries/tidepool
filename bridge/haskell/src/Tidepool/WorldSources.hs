-- | A decoded source domain has one immutable search order. Absolute labels
-- are compiler coordinates only. No lookup probes an ambient path.
module Tidepool.WorldSources
  ( WorldSources, WorldSource, worldSources, validateSourceFiles
  , sourceRoots, sourceDomain, moduleCandidates
  , sourceLabel, sourceRelative, sourceOrdinal, sourceBytes, sourceFingerprint
  , sourceDigest, sourceSha256, sourceEvidence
  , Lookup(..), lookupSource, lookupPath, lookupModule
  , VerificationFailure(..), verifySources, verifyResolutions
  , StageSource(..), VerifiedStageSources, verifyStageSources, recheckGeneratedSource
  ) where

import Control.Monad (forM_, unless)
import qualified Data.ByteString as BS
import Data.List (isPrefixOf, stripPrefix)
import qualified Data.Map.Lazy as Lazy
import qualified Data.Map.Strict as Map
import GHC.Utils.Fingerprint (Fingerprint, fingerprintByteString)
import System.FilePath
  ( addTrailingPathSeparator, hasTrailingPathSeparator, isAbsolute, normalise
  , pathSeparator, splitDirectories, takeDirectory, (</>) )

import Tidepool.ArtifactBytes
  ( ArtifactBytes, artifactBytes, artifactDigestBytes, artifactSha256, captureArtifactBytes )
import Tidepool.DependencyEvidence
  ( DependencySource(..), DependencyResolution(..), DependencyQualifier(..) )
import qualified Tidepool.DependencyEvidence as Dependency

data WorldSource = WorldSource !Int !FilePath !FilePath ArtifactBytes Fingerprint
type Files = Map.Map FilePath WorldSource
data WorldSources = WorldSources !BS.ByteString [FilePath] !(Map.Map FilePath Files) !ModuleIndex
data ModuleIndex = ModuleIndex !(Map.Map String ModuleSelection) [Files]
data ModuleSelection = ModuleSelection Lookup Lookup

sourceDomain :: WorldSources -> BS.ByteString
sourceDomain (WorldSources domain _ _ _) = domain

sourceRoots :: WorldSources -> [FilePath]
sourceRoots (WorldSources _ roots _ _) = roots

sourceLabel, sourceRelative :: WorldSource -> FilePath
sourceLabel (WorldSource _ _ label _ _) = label
sourceRelative (WorldSource _ relative _ _ _) = relative

sourceOrdinal :: WorldSource -> Int
sourceOrdinal (WorldSource ordinal _ _ _ _) = ordinal

sourceBytes, sourceDigest :: WorldSource -> BS.ByteString
sourceBytes (WorldSource _ _ _ body _) = artifactBytes body
sourceDigest (WorldSource _ _ _ body _) = artifactDigestBytes body

sourceSha256 :: WorldSource -> String
sourceSha256 (WorldSource _ _ _ body _) = artifactSha256 body

sourceFingerprint :: WorldSource -> Fingerprint
sourceFingerprint (WorldSource _ _ _ _ fingerprint) = fingerprint

sourceEvidence :: WorldSource -> DependencySource
sourceEvidence source = DependencySource (sourceLabel source) (sourceSha256 source)

canonical :: FilePath -> Bool
canonical path = not (null path || hasTrailingPathSeparator path || '\0' `elem` path)
  && normalise path == path && all (\part -> part /= "." && part /= "..") (splitDirectories path)

-- Checking consecutive names would miss A, A.hs, A/B.hs. Seek the first
-- possible descendant at a component boundary instead.
hasChildren :: Map.Map FilePath a -> FilePath -> Bool
hasChildren files path = case Map.lookupGE prefix files of
  Just (candidate,_) -> prefix `isPrefixOf` candidate
  Nothing -> False
  where prefix = addTrailingPathSeparator path

validateSourceFiles :: Map.Map FilePath a -> Either String ()
validateSourceFiles files = forM_ (Map.keys files) $ \path -> do
  unless (not (isAbsolute path) && canonical path) (Left "captured source path escapes its root")
  unless (not (hasChildren files path)) (Left "captured source file is also a directory")

-- The domain seal comes from the decoded capture, before labels are assigned.
-- Fingerprints and artifact digests are shared by all consumers of a source.
worldSources :: BS.ByteString -> [(FilePath,Map.Map FilePath BS.ByteString)] -> Either String WorldSources
worldSources domain inputs = do
  unless (BS.length domain == 32) (Left "invalid World source domain digest")
  forM_ inputs $ \(root,files) -> do
    unless (isAbsolute root && canonical root) (Left "invalid World source root")
    validateSourceFiles files
  let roots = [(root,Map.mapWithKey (issue ordinal root) files)
        | (ordinal,(root,files)) <- zip [0..] inputs]
      issue ordinal root relative bytes = WorldSource ordinal relative (root </> relative)
        (captureArtifactBytes bytes) (fingerprintByteString bytes)
      labels = Map.fromList [(addTrailingPathSeparator root,files) | (root,files) <- roots]
      order = Map.keys labels
  unless (Map.size labels == length roots && not (or (zipWith isPrefixOf order (drop 1 order))))
    (Left "ambiguous World source roots")
  pure (WorldSources domain (map fst roots) labels (indexModules (map snd roots)))

-- Neither an obstructing file nor a directory proves absence. The receiving
-- host requires a genuine negative witness for every earlier candidate.
data Lookup = Present WorldSource | Absent | Unavailable | Outside

lookupSource :: WorldSources -> FilePath -> Maybe WorldSource
-- Exact membership already proves canonical spelling. Both coordinates
-- were checked at capture. Only lookupPath needs to classify a miss.
lookupSource (WorldSources _ _ labels _) path = do
  (prefix,files) <- Map.lookupLE path labels
  relative <- stripPrefix prefix path
  Map.lookup relative files

lookupPath :: WorldSources -> FilePath -> Lookup
lookupPath (WorldSources _ _ labels _) path
  | not (canonical path) = Outside
  | Just (prefix,files) <- Map.lookupLE path labels
  , Just relative <- stripPrefix prefix path = lookupRelative files relative
  | Map.member (addTrailingPathSeparator path) labels = Unavailable
  | otherwise = Outside

lookupRelative :: Files -> FilePath -> Lookup
lookupRelative files path = case Map.lookup path files of
  Just file -> Present file
  Nothing
    | hasChildren files path || blocked (takeDirectory path) -> Unavailable
    | otherwise -> Absent
  where
    blocked "." = False
    blocked parent = Map.member parent files || blocked (takeDirectory parent)

moduleStem :: String -> FilePath
moduleStem = map (\c -> if c == '.' then pathSeparator else c)

sourceExtensions :: [String]
sourceExtensions = [".hs",".lhs",".hsig",".lhsig"]

-- Expose the same ordered labels to GHC for missing-module diagnostics.
moduleCandidates :: WorldSources -> String -> [FilePath]
moduleCandidates namespace name =
  [root </> moduleStem name ++ ext | root <- sourceRoots namespace, ext <- sourceExtensions]

-- The stem of a module has no dots. A file at a candidate path, or
-- underneath a directory at that path, therefore shares the prefix up to
-- the first dot. A file blocking a parent directory has no dots at all.
-- A name absent from this finite index need only search roots that can
-- contain such a parent. Never retain a caller's arbitrary negative queries.
indexModules :: [Files] -> ModuleIndex
indexModules roots = ModuleIndex selections possibleBlockers
  where
    selections = Lazy.fromList
      [(name,selectModule roots name)
      | files <- roots, path <- Map.keys files
      , let (prefix,suffix) = break (== '.') path, not (null suffix)
      , let name = map (\c -> if c == pathSeparator then '.' else c) prefix]
    possibleBlockers = filter (any (notElem '.') . Map.keys) roots

lookupModule :: WorldSources -> String -> Bool -> Lookup
lookupModule (WorldSources _ _ _ (ModuleIndex selections possibleBlockers)) name boot =
  case Map.findWithDefault (selectModule possibleBlockers name) name selections of
    ModuleSelection regular sibling -> if boot then sibling else regular

-- A SOURCE import requires the ordinary winner's own boot file. The
-- captured root is still in hand, even after passing an earlier orphan.
selectModule :: [Files] -> String -> ModuleSelection
selectModule roots name
  | pathSeparator `elem` name || isAbsolute stem || not (canonical stem) = both Outside
  | otherwise = choose [(files,lookupRelative files (stem ++ ext))
      | files <- roots, ext <- sourceExtensions]
  where
    stem = moduleStem name
    both result = ModuleSelection result result
    choose [] = both Absent
    choose ((_,Absent):rest) = choose rest
    choose ((files,Present file):_) =
      ModuleSelection (Present file) (lookupRelative files (sourceRelative file ++ "-boot"))
    choose ((_,other):_) = both other

data VerificationFailure
  = UnknownSource FilePath
  | ChangedSource FilePath
  | InvalidModule String
  | UnavailableCandidate String
  | ChangedResolution String (Maybe FilePath) (Maybe FilePath)
  | InvalidSearchPath String
  deriving (Eq,Show)

verifySources :: WorldSources -> [DependencySource] -> Either VerificationFailure ()
verifySources sources = mapM_ $ \row ->
  let path = dependencySourcePath row
  in case lookupSource sources path of
    Nothing -> Left (UnknownSource path)
    Just file -> unless (sourceEvidence file == row) (Left (ChangedSource path))

verifyResolutions :: WorldSources -> [DependencyResolution] -> Either VerificationFailure ()
verifyResolutions sources = mapM_ $ \row -> do
  let name = dependencyResolutionModule row
      boot = dependencyResolutionBoot row
      selected = dependencyResolutionSelected row
  -- Closed evidence uses only the ordered capture. Expanded paths belong
  -- to the ordinary filesystem resolver and cannot supply negative facts.
  unless (null (dependencyResolutionPaths row)) (Left (InvalidSearchPath name))
  winner <- case dependencyResolutionQualifier row of
    DependencyOtherUnit _ -> pure Nothing
    _ -> case lookupModule sources name boot of
      Present file -> pure (Just (sourceLabel file))
      Outside -> Left (InvalidModule name)
      Unavailable -> Left (UnavailableCandidate name)
      Absent -> pure Nothing
  unless (selected == winner) (Left (ChangedResolution name selected winner))

-- The generated input occurs exactly once outside the captured roots.
-- A private stage owns the bytes handed to GHC. Other issuers still bind a
-- physical source through publication.
data StageSource = FileStage | ResidentStage !ArtifactBytes
data VerifiedStageSources = VerifiedFile !DependencySource | VerifiedResident

verifyStageSources :: WorldSources -> StageSource -> DependencySource -> [DependencySource]
  -> IO (Maybe VerifiedStageSources)
verifyStageSources sources storage generated rows
  | isAbsolute target, canonical target, Outside <- lookupPath sources target = check Nothing rows
  | otherwise = pure Nothing
  where
    target = dependencySourcePath generated
    check seen [] = pure seen
    check seen (row:rest)
      | dependencySourcePath row == target = case seen of
          Just _ -> pure Nothing
          Nothing | row /= generated -> pure Nothing
          Nothing -> case storage of
            ResidentStage body
              | artifactSha256 body == dependencySourceSha256 row -> check (Just VerifiedResident) rest
              | otherwise -> pure Nothing
            FileStage -> do
              actual <- Dependency.sourceEvidence target
              if actual == generated then check (Just (VerifiedFile generated)) rest else pure Nothing
      | otherwise = case verifySources sources [row] of
          Left _ -> pure Nothing
          Right () -> check seen rest

recheckGeneratedSource :: VerifiedStageSources -> IO Bool
recheckGeneratedSource VerifiedResident = pure True
recheckGeneratedSource (VerifiedFile generated) =
  (== generated) <$> Dependency.sourceEvidence (dependencySourcePath generated)
