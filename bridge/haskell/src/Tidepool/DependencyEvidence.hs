{-# LANGUAGE OverloadedStrings #-}

-- | Versioned compiler dependency evidence written beside prepared artifacts.
-- The cache owner validates this document; the compiler owns producing it
-- because only the compiler knows which source and resolution paths it used.
module Tidepool.DependencyEvidence
  ( DependencyEvidence(..)
  , DependencySource(..)
  , DependencyResolution(..)
  , DependencyModule(..)
  , DependencyImport(..)
  , DependencyQualifier(..)
  , DependencySearchPath, captureDependencySearchPath, dependencyCandidates
  , renderDependencyQualifier
  , parseDependencyQualifier
  , ProductAvailability(..)
  , sourceEvidence
  , sourceEvidenceWithFingerprint
  , revalidateDependencyEvidence, revalidateDependencySources
  , validateDependencyEvidence, writeDependencyEvidence
  , encodeDependencyEvidence
  , selectedFreshHomeRequirements
  ) where

import qualified Crypto.Hash.SHA256 as SHA256
import qualified Data.ByteString as BS
import qualified Data.ByteString.Builder as B
import qualified Data.ByteString.Lazy as BL
import Data.Containers.ListUtils (nubOrd)
import Data.List (nub, sort, stripPrefix)
import Control.Monad (forM, unless)
import Numeric (showHex)
import System.Directory (makeAbsolute)
import System.FilePath (addTrailingPathSeparator, isRelative, normalise, pathSeparator, (</>))
import GHC.Fingerprint.Type (Fingerprint)
import GHC.Utils.Fingerprint (fingerprintByteString)

import Tidepool.Json (jsonStringUtf8)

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
  , dependencyResolutionCandidates :: [FilePath]
  } deriving (Eq)

-- | Ordered canonical root prefixes for the current compiler request. Distinct
-- absolute directories produce distinct candidates for the same relative name.
newtype DependencySearchPath = DependencySearchPath [FilePath]

captureDependencySearchPath :: [FilePath] -> IO DependencySearchPath
captureDependencySearchPath paths = do
  absolute <- mapM makeAbsolute (nubOrd paths)
  pure (DependencySearchPath (nubOrd (map (addTrailingPathSeparator . normalise) absolute)))

dependencyCandidates :: DependencySearchPath -> String -> Bool -> Maybe FilePath -> [FilePath]
dependencyCandidates (DependencySearchPath roots) name boot selected =
  case selected of
    Nothing -> candidates
    Just path -> case break (== path) candidates of
      (higher, _ : _) -> higher ++ [path]
      _ -> candidates ++ [path]
  where
    relative = map (\c -> if c == '.' then pathSeparator else c) name
    extensions = if boot then [".hs-boot", ".lhs-boot"] else [".hs", ".lhs", ".hsig", ".lhsig"]
    files = [normalise (relative ++ ext) | ext <- extensions]
    -- An absolute synthetic name ignores the search root under (</>).
    candidates
      | null roots = []
      | isRelative relative = [root ++ file | root <- roots, file <- files]
      | otherwise = files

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
        , dependencySourceSha256 = concatMap hexByte (BS.unpack (SHA256.hash bytes))
        }
    , fingerprintByteString bytes
    )
  where
    hexByte byte = let rendered = showHex byte "" in replicate (2 - length rendered) '0' ++ rendered

-- | Refuse publication when any consumed source changed after compilation.
revalidateDependencyEvidence :: DependencyEvidence -> IO Bool
revalidateDependencyEvidence = revalidateDependencySources . dependencySources

revalidateDependencySources :: [DependencySource] -> IO Bool
revalidateDependencySources sources = and <$> forM sources (\expected -> do
  actual <- sourceEvidence (dependencySourcePath expected)
  pure (dependencySourceSha256 actual == dependencySourceSha256 expected))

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
        <> ",\"candidates\":" <> array jsonStringUtf8 (dependencyResolutionCandidates item) <> "}"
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
