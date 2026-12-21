-- | A decoded source domain has one immutable search order. Absolute labels
-- are compiler coordinates only. No lookup probes an ambient path.
module Tidepool.WorldSources
  ( WorldSources, WorldSource, worldSources, validateSourceFiles
  , sourceRoots, sourceDomain, moduleCandidates
  , sourceLabel, sourceRelative, sourceOrdinal, sourceBytes, sourceFingerprint
  , sourceDigest, sourceSha256, sourceEvidence
  , Lookup(..), lookupSource, lookupPath, lookupModule
  , VerificationFailure(..), verifySources, verifyResolutions, verifyStageSources
  ) where

import Control.Monad (forM_, unless)
import qualified Data.ByteString as BS
import Data.List (isPrefixOf, stripPrefix)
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
data WorldSources = WorldSources !BS.ByteString [(FilePath,Files)] !(Map.Map FilePath Files)

sourceDomain :: WorldSources -> BS.ByteString
sourceDomain (WorldSources domain _ _) = domain

sourceRoots :: WorldSources -> [FilePath]
sourceRoots (WorldSources _ roots _) = map fst roots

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
  pure (WorldSources domain roots labels)

-- Neither an obstructing file nor a directory proves absence. The receiving
-- host requires a genuine negative witness for every earlier candidate.
data Lookup = Present WorldSource | Absent | Unavailable | Outside

lookupSource :: WorldSources -> FilePath -> Maybe WorldSource
lookupSource sources path = case lookupPath sources path of
  Present file -> Just file
  _ -> Nothing

lookupPath :: WorldSources -> FilePath -> Lookup
lookupPath (WorldSources _ _ labels) path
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

-- A SOURCE import first resolves the ordinary winner. Its boot file must
-- be adjacent to that exact source, even if an earlier orphan boot exists.
lookupModule :: WorldSources -> String -> Bool -> Lookup
lookupModule sources@(WorldSources _ roots _) name boot
  | pathSeparator `elem` name || isAbsolute stem || not (canonical stem) = Outside
  | otherwise = choose [lookupRelative files (stem ++ ext)
      | (_,files) <- roots, ext <- sourceExtensions]
  where
    stem = moduleStem name
    choose [] = Absent
    choose (Present file:_)
      | boot = lookupPath sources (sourceLabel file ++ "-boot")
      | otherwise = Present file
    choose (Absent:rest) = choose rest
    choose (other:_) = other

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

-- Only the independently issued generated targets are physical. A captured
-- source or an unknown label cannot acquire permission to read the host.
verifyStageSources :: WorldSources -> [(FilePath,String)] -> [DependencySource] -> IO Bool
verifyStageSources sources generated rows
  | Map.size targets /= length generated || not (all outside (Map.keys targets)) = pure False
  | otherwise = check targets rows
  where
    targets = Map.fromList generated
    outside path = isAbsolute path && canonical path && case lookupPath sources path of
      Outside -> True
      _ -> False
    check pending [] = pure (Map.null pending)
    check pending (row:rest) =
      let path = dependencySourcePath row
      in case Map.lookup path pending of
        Nothing -> case verifySources sources [row] of
          Left _ -> pure False
          Right () -> check pending rest
        Just expected
          | dependencySourceSha256 row /= expected -> pure False
          | otherwise -> do
              actual <- Dependency.sourceEvidence path
              if actual == row then check (Map.delete path pending) rest else pure False
