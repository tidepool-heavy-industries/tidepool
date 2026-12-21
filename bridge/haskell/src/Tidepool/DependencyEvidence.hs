{-# LANGUAGE OverloadedStrings #-}

-- | Versioned compiler dependency evidence written beside prepared artifacts.
-- The cache owner validates this document; the compiler owns producing it
-- because only the compiler knows which source and resolution paths it used.
module Tidepool.DependencyEvidence
  ( DependencyEvidence(..)
  , DependencySource(..)
  , DependencyResolution(..)
  , DependencyCandidate(LiteralCandidate), dependencyResolutionCandidates
  , DependencyModule(..)
  , DependencyImport(..)
  , DependencyQualifier(..)
  , DependencySearchPath, captureDependencySearchPath, dependencyCandidates
  , renderDependencyQualifier
  , parseDependencyQualifier
  , ProductAvailability(..)
  , sourceEvidence
  , sourceEvidenceWithFingerprint
  , revalidateDependencyEvidence, revalidateDependencySources, revalidateDependencyResolutions
  , validateDependencyEvidence, writeDependencyEvidence
  , WorldDependencyKey, worldDependencyKeyCharge, dependencyEvidenceCharge, writeWorldDependencyEvidence, writeWorldSelectedEvidence
  , encodeDependencyEvidence
  , selectedFreshHomeRequirements
  ) where

import qualified Codec.CBOR.Encoding as E
import Codec.CBOR.Write (toStrictByteString)
import qualified Crypto.Hash.SHA256 as SHA256
import qualified Data.ByteString as BS
import qualified Data.ByteString.Builder as B
import qualified Data.ByteString.Lazy as BL
import Data.Containers.ListUtils (nubOrd)
import Data.List (foldl', isPrefixOf, nub, sort, stripPrefix)
import qualified Data.Map.Strict as Map
import Control.Monad (foldM, forM, unless)
import Foreign.C.Error (eINTR, eNOENT, eNOTDIR, errnoToIOError, getErrno)
import Foreign.Marshal.Alloc (allocaBytes)
import GHC.IO.Encoding (getFileSystemEncoding)
import System.IO (TextEncoding)
import qualified System.OsPath.Posix as Posix
import System.Posix.Internals (c_stat, s_isdir, sizeof_stat, st_mode)
import System.Posix.PosixPath.FilePath (withFilePath)
import Numeric (showHex)
import System.Directory (makeAbsolute)
import System.FilePath (addTrailingPathSeparator, hasTrailingPathSeparator, isAbsolute, isRelative, normalise, pathSeparator, splitDirectories, (</>))
import GHC.Fingerprint.Type (Fingerprint)
import GHC.Utils.Fingerprint (fingerprintByteString)

import Tidepool.ArtifactBytes
  ( ArtifactBytes, DeliveredArtifact, FileOffer, artifactBytes, artifactDigestBytes
  , artifactLength, artifactSha256, captureArtifactBytes, deliverArtifact )
import Tidepool.Json (jsonStringUtf8, jsonStringContentsUtf8)

data DependencyEvidence = DependencyEvidence
  { dependencyCacheSafe :: Bool
  , dependencySelectionComplete :: Bool
  , dependencySources :: [DependencySource]
  , dependencyResolutions :: [DependencyResolution]
  , dependencyPackages :: [String]
  , dependencyModules :: [DependencyModule]
  } deriving (Eq)

-- | The fresh-source direct graph that produced the paired module products. This is
-- post-downsweep evidence; it does not by itself authorize a future compile
-- to reuse a module without running its own downsweep and interface checks.
data DependencyModule = DependencyModule
  { dependencyModuleUnit :: String
  , dependencyModuleName :: String
  , dependencyModuleBoot :: Bool
  , dependencyModuleSource :: FilePath
  , dependencyModuleImports :: [DependencyImport]
  , dependencyModuleProduct :: ProductAvailability
  } deriving (Eq)

data ProductAvailability
  = ProductReady
  | ProductBoot
  | ProductInterfaceOnly
  | ProductMissingInterface
  | ProductProjectionRejected
  deriving (Eq, Show)

-- Constructor order preserves the ordering of the existing wire spellings.
data DependencyQualifier
  = DependencyUnqualified
  | DependencyOtherUnit String
  | DependencyThisUnit String
  deriving (Eq, Ord, Show)

-- | Encode only at a dependency-evidence or exact-compilation wire boundary.
renderDependencyQualifier :: DependencyQualifier -> String
renderDependencyQualifier DependencyUnqualified = "none"
renderDependencyQualifier (DependencyThisUnit unit) = "this:" ++ unit
renderDependencyQualifier (DependencyOtherUnit unit) = "other:" ++ unit

-- | Validate the versioned wire qualifier before admitting typed evidence.
parseDependencyQualifier :: String -> Maybe DependencyQualifier
parseDependencyQualifier "none" = Just DependencyUnqualified
parseDependencyQualifier value
  | Just unit <- stripPrefix "this:" value, not (null unit) = Just (DependencyThisUnit unit)
  | Just unit <- stripPrefix "other:" value, not (null unit) = Just (DependencyOtherUnit unit)
  | otherwise = Nothing

data DependencyImport = DependencyImport
  { dependencyImportQualifier :: DependencyQualifier
  , dependencyImportName :: String
  , dependencyImportBoot :: Bool
  , dependencyImportSelected :: Maybe FilePath
  } deriving (Eq)

data DependencySource = DependencySource
  { dependencySourcePath :: FilePath
  , dependencySourceSha256 :: String
  } deriving (Eq)

data DependencyResolution = DependencyResolution
  { dependencyResolutionQualifier :: DependencyQualifier
  , dependencyResolutionModule :: String
  , dependencyResolutionBoot :: Bool
  , dependencyResolutionSelected :: Maybe FilePath
  , dependencyResolutionPaths :: [DependencyCandidate]
  } deriving (Eq)

-- Share each search root and suffix across their Cartesian product. The
-- original spelling owns textual equality. JSON escaping and filesystem
-- encoding are independent, and neither records any filesystem observation.
data PathPiece = PathPiece FilePath B.Builder (Maybe Posix.PosixPath)

pathPiece :: TextEncoding -> FilePath -> PathPiece
pathPiece encoding path = PathPiece path (jsonStringContentsUtf8 path)
  (either (const Nothing) Just (Posix.encodeWith encoding path))

data DependencyCandidate
  = LiteralCandidate FilePath
  | RootedCandidate PathPiece PathPiece

candidatePath :: DependencyCandidate -> FilePath
candidatePath (LiteralCandidate path) = path
candidatePath (RootedCandidate (PathPiece root _ _) (PathPiece file _ _)) = root ++ file

candidateMatches :: FilePath -> DependencyCandidate -> Bool
candidateMatches path (LiteralCandidate file) = file == path
candidateMatches path (RootedCandidate (PathPiece root _ _) (PathPiece file _ _)) =
  stripPrefix root path == Just file

dependencyResolutionCandidates :: DependencyResolution -> [FilePath]
dependencyResolutionCandidates = map candidatePath . dependencyResolutionPaths

-- A decoded path and its search-path representation carry the same evidence.
instance Eq DependencyCandidate where
  LiteralCandidate path == other = candidateMatches path other
  other == LiteralCandidate path = candidateMatches path other
  left@(RootedCandidate (PathPiece a _ _) (PathPiece b _ _))
    == right@(RootedCandidate (PathPiece c _ _) (PathPiece d _ _))
    | a == c = b == d
    | otherwise = candidatePath left == candidatePath right

encodeCandidate :: DependencyCandidate -> B.Builder
encodeCandidate (LiteralCandidate path) = jsonStringUtf8 path
encodeCandidate (RootedCandidate (PathPiece _ root _) (PathPiece _ file _)) = "\"" <> root <> file <> "\""

-- | Ordered canonical root prefixes for the current compiler request. Distinct
-- absolute directories produce distinct candidates for the same relative name.
data DependencySearchPath = DependencySearchPath TextEncoding [PathPiece]

captureDependencySearchPath :: [FilePath] -> IO DependencySearchPath
captureDependencySearchPath paths = do
  absolute <- mapM makeAbsolute (nubOrd paths)
  let roots = nubOrd (map (addTrailingPathSeparator . normalise) absolute)
  encoding <- getFileSystemEncoding
  pure (DependencySearchPath encoding (map (pathPiece encoding) roots))

dependencyCandidates :: DependencySearchPath -> String -> Bool -> Maybe FilePath -> [DependencyCandidate]
dependencyCandidates (DependencySearchPath encoding roots) name boot selected =
  case selected of
    Nothing -> candidates
    Just path -> takeWhile (not . candidateMatches path) candidates ++ [LiteralCandidate path]
  where
    relative = map (\c -> if c == '.' then pathSeparator else c) name
    extensions = if boot then [".hs-boot", ".lhs-boot"] else [".hs", ".lhs", ".hsig", ".lhsig"]
    files = [normalise (relative ++ ext) | ext <- extensions]
    suffixes = map (pathPiece encoding) files
    -- An absolute synthetic name ignores the search root under (</>).
    candidates
      | null roots = []
      | isRelative relative = [RootedCandidate root file | root <- roots, file <- suffixes]
      | otherwise = map LiteralCandidate files

-- | Selected fresh-source home imports only. Package imports have no selected
-- source; an owner is resolved through the same downsweep source selection,
-- including boot witnesses. Retained exact imports belong to ExactCompilation.
selectedFreshHomeRequirements :: DependencyEvidence -> String -> String -> Either String [(String, String)]
selectedFreshHomeRequirements evidence unit owner = do
  node <- case [node | node <- dependencyModules evidence
    , dependencyModuleUnit node == unit, dependencyModuleName node == owner
    , not (dependencyModuleBoot node)] of
    [node] -> Right node
    _ -> Left "supporting original lacks one dependency owner"
  sort . nub <$> mapM selected
    [edge | edge <- dependencyModuleImports node, Just _ <- [dependencyImportSelected edge]]
  where
    selected edge = case
        [node | node <- dependencyModules evidence
          , Just (dependencyModuleSource node) == dependencyImportSelected edge
          , dependencyModuleName node == dependencyImportName edge
          , dependencyModuleBoot node == dependencyImportBoot edge
          , dependencyModuleUnit node == unit
          , any ((== dependencyModuleSource node) . dependencySourcePath) (dependencySources evidence)] of
      [node] -> Right (dependencyModuleUnit node, dependencyModuleName node)
      _ -> Left "selected home import lacks one captured dependency owner"

sourceEvidence :: FilePath -> IO DependencySource
sourceEvidence path = fst <$> sourceEvidenceWithFingerprint path

-- | Compute both digest families from one immutable read. The GHC fingerprint
-- can be compared with a 'ModSummary'; SHA-256 is persisted cache evidence.
sourceEvidenceWithFingerprint :: FilePath -> IO (DependencySource, Fingerprint)
sourceEvidenceWithFingerprint path = do
  bytes <- BS.readFile path
  pure
    ( DependencySource
        { dependencySourcePath = path
        , dependencySourceSha256 = renderDigest (SHA256.hash bytes)
        }
    , fingerprintByteString bytes
    )

renderDigest :: BS.ByteString -> String
renderDigest = concatMap hexByte . BS.unpack
  where
    hexByte byte = let rendered = showHex byte "" in replicate (2 - length rendered) '0' ++ rendered

-- | Refuse publication when any consumed source changed after compilation.
revalidateDependencyEvidence :: DependencyEvidence -> IO Bool
revalidateDependencyEvidence = revalidateDependencySources . dependencySources

revalidateDependencySources :: [DependencySource] -> IO Bool
revalidateDependencySources sources = and <$> forM sources (\expected -> do
  actual <- sourceEvidence (dependencySourcePath expected)
  pure (dependencySourceSha256 actual == dependencySourceSha256 expected))

-- Follow links like Finder, checking all candidates before the selected
-- source (or all of them for a package import). A directory cannot shadow
-- a file. An inaccessible path does not establish absence. Use the pinned
-- base stat wrapper so ordinary misses need no exception or path decoding.
revalidateDependencyResolutions :: [DependencyResolution] -> IO Bool
revalidateDependencyResolutions rows = allocaBytes sizeof_stat $ \status -> do
  let check name candidate = do
        result <- c_stat name status
        if result == 0 then s_isdir <$> st_mode status else do
          err <- getErrno
          if err == eINTR then check name candidate
          else if err == eNOENT || err == eNOTDIR then pure True
          else ioError (errnoToIOError "revalidateDependencyResolutions" err Nothing (Just (candidatePath candidate)))
      observe valid candidate = do
        path <- case candidate of
          RootedCandidate (PathPiece _ _ (Just root)) (PathPiece _ _ (Just suffix)) -> pure (root <> suffix)
          _ -> Posix.encodeFS (candidatePath candidate)
        missing <- withFilePath path (\name -> check name candidate)
        pure $! valid && missing
      row valid resolution = foldM observe valid $ case dependencyResolutionSelected resolution of
        Nothing -> dependencyResolutionPaths resolution
        Just selected -> takeWhile (not . candidateMatches selected) (dependencyResolutionPaths resolution)
  foldM row True rows

-- Publication keeps the consumed source receipts paired with these artifacts.
validateDependencyEvidence :: DependencyEvidence -> IO ()
validateDependencyEvidence evidence = do
  unchanged <- revalidateDependencyEvidence evidence
  unless unchanged (ioError (userError "source changed while compiler artifacts were being published"))

writeDependencyEvidence :: FilePath -> DependencyEvidence -> IO BS.ByteString
writeDependencyEvidence outDir evidence = do
  validateDependencyEvidence evidence
  let bytes = encodeDependencyEvidence evidence
  BS.writeFile (outDir </> "dependencies.json") bytes
  pure bytes

-- Only this ordered, root-relative part of a World stage is eligible for
-- encoding reuse. Source checks and the binding to this stage remain fresh.
newtype WorldDependencyKey = WorldDependencyKey DependencyEvidence deriving Eq

-- Charge boxed characters, list cells and records conservatively per
-- occurrence. Force each field before retention to drop compiler closures.
worldDependencyKeyCharge :: WorldDependencyKey -> Integer
worldDependencyKeyCharge (WorldDependencyKey evidence) = dependencyEvidenceCharge evidence

dependencyEvidenceCharge :: DependencyEvidence -> Integer
dependencyEvidenceCharge evidence =
  dependencyCacheSafe evidence `seq` dependencySelectionComplete evidence `seq`
    1024 + rows source (dependencySources evidence)
      + rows resolution (dependencyResolutions evidence)
      + rows text (dependencyPackages evidence)
      + rows node (dependencyModules evidence)
  where
    rows f = foldl' (\total x -> total + 128 + f x) 0
    text = (48 *) . toInteger . foldl' (\n c -> c `seq` n+1) (0 :: Int)
    source (DependencySource path sha) = text path + text sha
    resolution (DependencyResolution q name boot selected candidates) =
      boot `seq` text (renderDependencyQualifier q) + text name + maybe 0 text selected
        + rows (text . candidatePath) candidates
    node (DependencyModule unit name boot path imports product') =
      boot `seq` product' `seq` text unit + text name + text path + rows edge imports
    edge (DependencyImport q name boot selected) =
      boot `seq` text (renderDependencyQualifier q) + text name + maybe 0 text selected

generatedMarker :: FilePath
generatedMarker = "@generated-source"

worldDependencyParts :: [FilePath] -> (FilePath,BS.ByteString) -> DependencyEvidence
  -> Either String (WorldDependencyKey,Int,Int,DependencyEvidence)
worldDependencyParts aliases (generated,sha) evidence = do
  unless (not (dependencyCacheSafe evidence || dependencySelectionComplete evidence))
    (Left "World evidence cannot authorize ordinary dependency reuse")
  relative <- relativeWorldEvidence aliases (Just generated) evidence
  (si,source,support) <- extract dependencySourcePath (dependencySources relative)
  (mi,target,modules) <- extract dependencyModuleSource (dependencyModules relative)
  unless (BS.length sha == 32 && dependencySourceSha256 source == renderDigest sha)
    (Left "World generated dependency differs from its source snapshot")
  let base = relative {dependencySources=support,dependencyModules=modules}
      delta = relative {dependencySources=[source],dependencyModules=[target],
        dependencyResolutions=[],dependencyPackages=[]}
  pure (WorldDependencyKey base,si,mi,delta)
  where
    extract :: (a -> FilePath) -> [a] -> Either String (Int,a,[a])
    extract field xs = case break ((== generatedMarker) . field) xs of
      (before,row:after) | all ((/= generatedMarker) . field) after ->
        Right (length before,row,before ++ after)
      _ -> Left "World dependencies lack a unique generated target"

-- The ordinal names an alias in the completion's original order. Require
-- component boundaries. The sealed domain and the import key determine
-- the complete search. Only fresh evidence can name the generated target.
relativeWorldEvidence :: [FilePath] -> Maybe FilePath -> DependencyEvidence -> Either String DependencyEvidence
relativeWorldEvidence aliases generated evidence = do
  unless (all isAbsolute aliases && Map.size roots == length aliases
      && not (or (zipWith isPrefixOf ordered (drop 1 ordered))))
    (Left "World source aliases are ambiguous")
  sources <- forM (dependencySources evidence) $ \row -> do
    file <- relative (dependencySourcePath row)
    pure row {dependencySourcePath=file}
  -- Module rows and import edges share the coordinates already checked on
  -- source rows. References without a source row still require a full check.
  let labels = Map.fromList (zip (map dependencySourcePath (dependencySources evidence))
        (map dependencySourcePath sources))
      coordinate path = maybe (relative path) Right (Map.lookup path labels)
  modules <- mapM (moduleRow coordinate) (dependencyModules evidence)
  resolutions <- forM (dependencyResolutions evidence) $ \row -> do
    selected <- traverse coordinate (dependencyResolutionSelected row)
    unless (null (dependencyResolutionPaths row))
      (Left "World resolution carries physical search candidates")
    pure row {dependencyResolutionSelected=selected}
  pure evidence {dependencySources=sources,dependencyModules=modules,dependencyResolutions=resolutions}
  where
    roots = Map.fromList [(addTrailingPathSeparator alias,show i ++ "/")
      | (i,alias) <- zip [0 :: Int ..] aliases]
    ordered = Map.keys roots
    relative path
      | Just path == generated = Right generatedMarker
      | Just (root,prefix) <- Map.lookupLE path roots
      , Just suffix <- stripPrefix root path
      , not (null suffix || hasTrailingPathSeparator suffix), isRelative suffix
      , normalise suffix == suffix, all (`notElem` [".",".."]) (splitDirectories suffix) =
          Right (prefix ++ suffix)
      | otherwise = Left "World dependency path leaves the captured source roots"
    moduleRow coordinate row = do
      path <- coordinate (dependencyModuleSource row)
      imports <- forM (dependencyModuleImports row) $ \edge -> do
        selected <- traverse coordinate (dependencyImportSelected edge)
        pure edge {dependencyImportSelected=selected}
      pure row {dependencyModuleSource=path,dependencyModuleImports=imports}

type ReuseWorldEncoding = WorldDependencyKey -> ArtifactBytes -> IO (Bool,ArtifactBytes)

writeWorldDependencyBody :: ReuseWorldEncoding -> FileOffer -> FilePath -> String -> WorldDependencyKey
  -> IO (E.Encoding,(FilePath,DeliveredArtifact))
writeWorldDependencyBody reuse offered directory suffix key@(WorldDependencyKey evidence) = do
  (_,body) <- reuse key (captureArtifactBytes (encodeDependencyEvidence evidence))
  let file = directory </> (artifactSha256 body ++ suffix)
      reference = E.encodeBytes (artifactDigestBytes body) <> E.encodeInt (artifactLength body)
  output <- deliverArtifact offered body (BS.writeFile file (artifactBytes body))
  pure (reference,(file,output))

writeWorldSelectedEvidence :: ReuseWorldEncoding -> FileOffer -> FilePath -> BS.ByteString -> [FilePath]
  -> DependencyEvidence -> IO (E.Encoding,(FilePath,DeliveredArtifact))
writeWorldSelectedEvidence reuse offered directory domain aliases evidence = do
  unless (BS.length domain == 32) (fail "World selection source domain is malformed")
  unless (dependencyCacheSafe evidence && dependencySelectionComplete evidence)
    (fail "World source selection lacks complete dependency evidence")
  relative <- either fail pure (relativeWorldEvidence aliases Nothing evidence)
  (reference,output) <- writeWorldDependencyBody reuse offered directory ".selected.cbor" (WorldDependencyKey relative)
  pure (E.encodeListLen 4 <> E.encodeString "TPCWSELECT2" <> reference <> E.encodeBytes domain,output)

writeWorldDependencyEvidence
  :: ReuseWorldEncoding
  -> FileOffer -> FilePath -> BS.ByteString -> [FilePath] -> (FilePath,BS.ByteString)
  -> DependencyEvidence -> IO (BS.ByteString,(FilePath,DeliveredArtifact))
writeWorldDependencyEvidence reuse offered directory domain aliases generated evidence = do
  unless (BS.length domain == 32) (fail "World dependency source domain is malformed")
  (key,si,mi,target) <- either fail pure
    (worldDependencyParts aliases generated evidence)
  (reference,output) <- writeWorldDependencyBody reuse offered directory ".dependencies.cbor" key
  let descriptor = toStrictByteString (E.encodeListLen 7 <> E.encodeString "TPCWDEPS2" <> reference
        <> E.encodeInt si <> E.encodeInt mi <> E.encodeBytes (encodeDependencyEvidence target)
        <> E.encodeBytes domain)
  BS.writeFile (directory </> "dependencies.cbor") descriptor
  pure (descriptor,output)

-- The exact UTF-8 representation is signed by product certificates and embedded
-- in exact-source receipts. Keep field order and escaping stable.
encodeDependencyEvidence :: DependencyEvidence -> BS.ByteString
encodeDependencyEvidence evidence = BL.toStrict $ B.toLazyByteString $
  "{\"version\":4,\"cache_safe\":" <> bool (dependencyCacheSafe evidence)
    <> ",\"selection_complete\":" <> bool (dependencySelectionComplete evidence)
    <> ",\"sources\":" <> array source (dependencySources evidence)
    <> ",\"resolutions\":" <> array resolution (dependencyResolutions evidence)
    <> ",\"packages\":" <> array jsonStringUtf8 (dependencyPackages evidence)
    <> ",\"modules\":" <> array moduleNode (dependencyModules evidence) <> "}"
  where
    bool True = "true"
    bool False = "false"
    array _ [] = "[]"
    array encode (x:xs) = "[" <> encode x <> foldMap (("," <>) . encode) xs <> "]"
    selected = maybe "null" jsonStringUtf8
    source item =
      "{\"path\":" <> jsonStringUtf8 (dependencySourcePath item)
        <> ",\"sha256\":" <> jsonStringUtf8 (dependencySourceSha256 item) <> "}"
    resolution item =
      "{\"qualifier\":" <> jsonStringUtf8 (renderDependencyQualifier (dependencyResolutionQualifier item))
        <> ",\"module\":" <> jsonStringUtf8 (dependencyResolutionModule item)
        <> ",\"boot\":" <> bool (dependencyResolutionBoot item)
        <> ",\"selected\":" <> selected (dependencyResolutionSelected item)
        <> ",\"candidates\":" <> array encodeCandidate (dependencyResolutionPaths item) <> "}"
    moduleNode item =
      "{\"unit\":" <> jsonStringUtf8 (dependencyModuleUnit item)
        <> ",\"module\":" <> jsonStringUtf8 (dependencyModuleName item)
        <> ",\"boot\":" <> bool (dependencyModuleBoot item)
        <> ",\"source\":" <> jsonStringUtf8 (dependencyModuleSource item)
        <> ",\"imports\":" <> array importNode (dependencyModuleImports item)
        <> ",\"product\":" <> jsonStringUtf8 (productAvailability (dependencyModuleProduct item)) <> "}"
    importNode item =
      "{\"qualifier\":" <> jsonStringUtf8 (renderDependencyQualifier (dependencyImportQualifier item))
        <> ",\"module\":" <> jsonStringUtf8 (dependencyImportName item)
        <> ",\"boot\":" <> bool (dependencyImportBoot item)
        <> ",\"selected\":" <> selected (dependencyImportSelected item) <> "}"
    productAvailability ProductReady = "ready"
    productAvailability ProductBoot = "boot"
    productAvailability ProductInterfaceOnly = "interface_only"
    productAvailability ProductMissingInterface = "missing_interface"
    productAvailability ProductProjectionRejected = "projection_rejected"
