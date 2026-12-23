{-# LANGUAGE OverloadedStrings #-}
{-# LANGUAGE RankNTypes #-}

-- | Read-only projection of an already-issued TPHOMEOWNERS v9 certificate.
-- The constructor is private so callers cannot mint or alter native evidence.
module Tidepool.NativeOriginalCensus
  ( OriginalNativeCensus, HomeOwner
  , readOriginalNativeCensus, readOriginalNativeCensusWith, decodeOriginalNativeCensusBody
  , nativeCensusIsComplete, nativeCensusOwner, nativeCensusSourceOwners, nativeCensusSourceRequirements
  , ExactOriginalGroup(..), nativeCensusExactGroups, selectNativeCensusGroups, nativeCensusSelectionMatches
  , NativeGroupObservation, NativeGlobalObservation, NativeImportObservation(..)
  , nativeCensusGroupObservations, nativeCensusGroupAt, selectNativeCensusGroupObservations
  , nativeGroupExact, nativeGroupOrdinal, nativeGroupBinders, nativeGroupGlobals
  , nativeGlobalIdentity, nativeGlobalRep, nativeGlobalSignature, nativeGlobalEvaluated, nativeGlobalImport
  , nativeCensusRequirements
  , nativeCensusCanonicalCertificate, nativeCensusGroupSiteMetadata
  ) where

import Codec.CBOR.Decoding
  ( Decoder, TokenType(TypeNull), decodeBool, decodeNull, peekTokenType
  , decodeBytesCanonical, decodeListLenCanonical, decodeStringCanonical
  , decodeWordCanonical, decodeWord64Canonical )
import Codec.CBOR.Read (deserialiseFromBytes)
import Control.Monad (replicateM, unless, when, zipWithM)
import Data.ByteString qualified as BS
import Data.ByteString.Lazy qualified as BL
import Data.Map.Strict qualified as Map
import Data.Set qualified as Set
import Data.Text qualified as T
import Data.Word (Word8, Word32, Word64)
import System.FilePath (isAbsolute)
import Tidepool.ArtifactBytes (ArtifactBytes, captureArtifactBytes, artifactBytes, checkArtifactSeal)
import Tidepool.BoundedRead (readFileAtMost)
import Tidepool.ExecutionSchema
  ( ResultContract(..), RuntimeRep(..), Signature(..), SymbolIdentity(..) )

data Coverage = Complete | Selected deriving (Eq, Show)

nativeCensusIsComplete :: OriginalNativeCensus -> Bool
nativeCensusIsComplete census = censusCoverage census == Complete

data OriginalNativeCensus = OriginalNativeCensus
  { censusOwner :: !(String, String, String, String, String)
  , censusGroups :: ![NativeGroupObservation]
  , censusObservedGroups :: !(Map.Map Word NativeGroupObservation)
  , censusRequirements :: !InterfaceSeals
  , censusCanonicalCertificate :: !(Maybe String)
  , censusCoverage :: !Coverage
  , censusSourceOwners :: ![HomeOwner]
  } deriving (Eq, Show)

-- Full physical child identities belong to the authenticated witness. Group
-- coordinates alone cannot prove that a receiving carrier has the same bytes.
nativeCensusSourceOwners :: OriginalNativeCensus -> [(String,String,String,String,String)]
nativeCensusSourceOwners = censusSourceOwners

-- The authenticated import and its physical carrier are issued by the same
-- census. An ordinal or module version alone cannot stand in for both seals.
nativeCensusSourceRequirements :: OriginalNativeCensus -> [NativeGroupObservation]
  -> Either String [(HomeOwner,Word,SymbolIdentity)]
nativeCensusSourceRequirements census groups = traverse source
  [(unit,name,version,ordinal,binder) | group <- groups, global <- nativeGroupGlobals group
    , NativeSourceImport unit name version ordinal binder <- [nativeGlobalImport global]]
  where
    sources = Map.fromList [((unit,name,version),owner)
      | owner@(unit,name,version,_,_) <- nativeCensusSourceOwners census]
    source (unit,name,version,ordinal,binder) = do
      owner <- maybe (Left "native source import lost its recorded backing") Right
        (Map.lookup (unit,name,version) sources)
      pure (owner,ordinal,binder)

-- The authenticated census owns both projections once. Requests select existing
-- group facts by ordinal; they cannot supply replacement binder/global outlines.
data ExactOriginalGroup = ExactOriginalGroup
  { originalOrdinal :: Word, originalBinders :: [SymbolIdentity]
  , originalGlobals :: [(SymbolIdentity, Bool)]
  } deriving (Eq, Show)

nativeCensusExactGroups :: OriginalNativeCensus -> [ExactOriginalGroup]
nativeCensusExactGroups = map nativeGroupExact . censusGroups

selectNativeCensusGroups :: OriginalNativeCensus -> [Word] -> Either String [ExactOriginalGroup]
selectNativeCensusGroups census ordinals =
  map nativeGroupExact <$> selectNativeCensusGroupObservations census ordinals

nativeCensusSelectionMatches :: OriginalNativeCensus -> [ExactOriginalGroup] -> Bool
nativeCensusSelectionMatches census groups =
  Set.size (Set.fromList (map originalOrdinal groups)) == length groups
    && all (\group -> (nativeGroupExact <$> nativeCensusGroupAt census (originalOrdinal group)) == Just group) groups

-- Full observations remain with the authenticated census. The outline used by
-- recovery is a projection, not a replacement for exact executable imports.
data NativeGroupObservation = NativeGroupObservation
  { nativeGroupExact :: !ExactOriginalGroup
  , nativeGroupGlobals :: ![NativeGlobal]
  , groupBodyDigest :: !BS.ByteString
  , groupSites :: !(Maybe BS.ByteString)
  } deriving (Eq, Show)

type NativeGlobalObservation = NativeGlobal

data NativeImportObservation
  = NativeSourceImport String String String Word SymbolIdentity
  | NativeRetainedImport SymbolIdentity Word64
  | NativePackageImport String String String SymbolIdentity
  | NativeOriginalBindingImport String String (BS.ByteString,BS.ByteString) (BS.ByteString,BS.ByteString)
  deriving (Eq, Show)

nativeGroupOrdinal :: NativeGroupObservation -> Word
nativeGroupOrdinal = originalOrdinal . nativeGroupExact

nativeGroupBinders :: NativeGroupObservation -> [SymbolIdentity]
nativeGroupBinders = originalBinders . nativeGroupExact

nativeGlobalIdentity :: NativeGlobalObservation -> SymbolIdentity
nativeGlobalIdentity = nativeIdentity

nativeGlobalRep :: NativeGlobalObservation -> RuntimeRep
nativeGlobalRep = nativeRep

nativeGlobalSignature :: NativeGlobalObservation -> Maybe Signature
nativeGlobalSignature = nativeSignature

nativeGlobalEvaluated :: NativeGlobalObservation -> Bool
nativeGlobalEvaluated = nativeEvaluated

nativeGlobalImport :: NativeGlobalObservation -> NativeImportObservation
nativeGlobalImport global = case nativeImportOwner global of
  SourceImport unit name version ordinal binder -> NativeSourceImport unit name version ordinal binder
  RetainedImport identityValue generation -> NativeRetainedImport identityValue generation
  PackageImport unit name seal binder -> NativePackageImport unit name seal binder
  OriginalBindingImport unit name interface original -> NativeOriginalBindingImport unit name interface original

nativeCensusGroupObservations :: OriginalNativeCensus -> [NativeGroupObservation]
nativeCensusGroupObservations = censusGroups

nativeCensusGroupAt :: OriginalNativeCensus -> Word -> Maybe NativeGroupObservation
nativeCensusGroupAt census ordinal = Map.lookup ordinal (censusObservedGroups census)

selectNativeCensusGroupObservations :: OriginalNativeCensus -> [Word]
  -> Either String [NativeGroupObservation]
selectNativeCensusGroupObservations census ordinals
  | length ordinals > 65536 = Left "selected native ordinal count exceeds bound"
  | Set.size (Set.fromList ordinals) /= length ordinals = Left "duplicate selected native ordinal"
  | otherwise = mapM find ordinals
  where
    find ordinal = maybe (Left "selected native ordinal is absent from its authenticated census")
      Right (nativeCensusGroupAt census ordinal)

nativeCensusOwner :: OriginalNativeCensus -> (String, String, String, String, String)
nativeCensusOwner = censusOwner

nativeCensusRequirements :: OriginalNativeCensus -> Map.Map (String, String) String
nativeCensusRequirements = censusRequirements

nativeCensusCanonicalCertificate :: OriginalNativeCensus -> Maybe String
nativeCensusCanonicalCertificate = censusCanonicalCertificate

nativeCensusGroupSiteMetadata :: OriginalNativeCensus -> Word -> Maybe BS.ByteString
nativeCensusGroupSiteMetadata census ordinal = nativeCensusGroupAt census ordinal >>= groupSites

type HomeOwner = (String, String, String, String, String)
type InterfaceSeals = Map.Map (String, String) String

data NativeGlobal = NativeGlobal
  { nativeIdentity :: !SymbolIdentity
  , nativeRep :: !RuntimeRep
  , nativeSignature :: !(Maybe Signature)
  , nativeEvaluated :: !Bool
  , nativeImportOwner :: !ImportOwner
  } deriving (Eq, Show)

data ImportOwner
  = SourceImport String String String Word SymbolIdentity
  | RetainedImport SymbolIdentity Word64
  | PackageImport String String String SymbolIdentity
  | OriginalBindingImport String String (BS.ByteString,BS.ByteString) (BS.ByteString,BS.ByteString)
  deriving (Eq, Show)

readOriginalNativeCensus :: FilePath -> String -> IO OriginalNativeCensus
readOriginalNativeCensus = readOriginalNativeCensusWith (\path bound -> readFileAtMost path (bound + 1))

readOriginalNativeCensusWith :: (FilePath -> Int -> IO BS.ByteString) -> FilePath -> String -> IO OriginalNativeCensus
readOriginalNativeCensusWith readInput path expectedSha = do
  unless (isAbsolute path) (fail "native original census path must be absolute")
  unless (canonicalDigest expectedSha) (fail "invalid native original census descriptor SHA256")
  bytes <- readInput path censusByteLimit
  when (BS.length bytes > censusByteLimit) (fail "native original census exceeds 32 MiB")
  decodeOriginalNativeCensusBody expectedSha (captureArtifactBytes bytes)

decodeOriginalNativeCensusBody :: String -> ArtifactBytes -> IO OriginalNativeCensus
decodeOriginalNativeCensusBody expectedSha body = do
  either fail pure (checkArtifactSeal expectedSha body)
  let bytes = artifactBytes body
  when (BS.length bytes > censusByteLimit) (fail "native original census exceeds 32 MiB")
  decodeFrame "native original census" decodeCensus bytes

-- Each CBOR frame must end exactly at its declared boundary. The grammar
-- uses only canonical definite-length values, booleans and null. Check each
-- token at ingress and check table ordering before constructing any map.
decodeFrame :: MonadFail m => String -> (forall s. Decoder s a) -> BS.ByteString -> m a
decodeFrame label decoder bytes = case deserialiseFromBytes decoder (BL.fromStrict bytes) of
  Right (remaining, result) | BL.null remaining -> pure result
  Left failure -> fail ("invalid " ++ label ++ ": " ++ show failure)
  _ -> fail ("trailing bytes in " ++ label)

censusByteLimit :: Int
censusByteLimit = 32 * 1024 * 1024

censusVersion :: Word
censusVersion = 9

decodeCensus :: Decoder s OriginalNativeCensus
decodeCensus = do
  array 4
  magic <- text
  version <- decodeWordCanonical
  unless (magic == "TPHOMEOWNERS" && version == censusVersion) (fail "unsupported TPHOMEOWNERS certificate")
  header <- decodeBytesCanonical
  leaves <- vector 65536 decodeBytesCanonical
  decodeFrame "native header" (decodeHeader leaves) header

decodeHeader :: [BS.ByteString] -> Decoder s OriginalNativeCensus
decodeHeader leaves = do
  array 8
  owner <- homeOwner
  tag <- text
  coverage <- case tag of
    "complete" -> pure Complete
    "selected" | not (null leaves) -> pure Selected
    _ -> fail "invalid HOME coverage"
  sources <- vector 65536 homeOwner
  packages <- interfaceSeals 4096
  _ <- optional nonzeroDigest -- execution-source seal
  requirements <- interfaceSeals 65536
  canonical <- optional nonzeroDigest
  edges <- vector 65536 (array 2 >> ((,) <$> decodeU32 <*> vector 65536 decodeImportOwner))
  unless (length leaves == length edges) (fail "native fragment roster")
  groups <- zipWithM (\edge -> decodeFrame "native fragment" (nativeGroup edge)) edges leaves
  observed <- indexGroups owner groups sources packages requirements
  pure OriginalNativeCensus
    { censusCoverage = coverage, censusOwner = owner
    , censusGroups = groups, censusObservedGroups = observed
    , censusRequirements = requirements, censusCanonicalCertificate = canonical
    , censusSourceOwners = sources }

nativeGroup :: (Word,[ImportOwner]) -> Decoder s NativeGroupObservation
nativeGroup (selected, imports) = do
  array 5
  ordinal <- decodeU32
  digestBytes <- decodeBytesCanonical
  unless (ordinal == selected && BS.length digestBytes == 32)
    (fail "native fragment identity")
  binders <- vector 65536 identity
  slots <- vector 65536 $ do
    array 4
    NativeGlobal <$> identity <*> runtimeRep <*> optional decodeSignature <*> decodeBool
  unless (length slots == length imports) (fail "native fragment ordered import count")
  let globals = zipWith ($) slots imports
      exact = ExactOriginalGroup ordinal binders
        [(nativeIdentity global, requiresDefinition global) | global <- globals]
  sites <- optional decodeBytesCanonical
  pure NativeGroupObservation
    { nativeGroupExact = exact, nativeGroupGlobals = globals
    , groupBodyDigest = digestBytes, groupSites = sites }

decodeImportOwner :: Decoder s ImportOwner
decodeImportOwner = do
  count <- decodeListLenCanonical
  tag <- text
  case (tag, count) of
    ("source", 6) -> do
      unit <- text
      moduleName <- text
      version <- optional digest
      ordinal <- decodeU32
      binder <- identity
      case version of
        Just value -> pure (SourceImport unit moduleName value ordinal binder)
        Nothing -> fail "stored home source owner lacks its module version"
    ("retained", 3) -> RetainedImport <$> identity <*> decodeWord64Canonical
    ("package", 5) -> PackageImport <$> text <*> text <*> digest <*> identity
    ("original-binding", 5) -> OriginalBindingImport <$> text <*> text <*> artifactBinding <*> artifactBinding
    _ -> fail "invalid native import owner tag or arity"

artifactBinding :: Decoder s (BS.ByteString,BS.ByteString)
artifactBinding = array 2 >> ((,) <$> bindingDigest <*> bindingDigest)
  where
    bindingDigest = do
      value <- decodeBytesCanonical
      unless (BS.length value == 32) (fail "invalid native artifact binding digest width")
      pure value

homeOwner :: Decoder s HomeOwner
homeOwner = do
  array 5
  unit <- text
  moduleName <- text
  version <- digest
  interfaceSha <- digest
  productSha <- digest
  unless (not (null unit) && not (null moduleName)) (fail "empty native owner identity")
  pure (unit, moduleName, version, interfaceSha, productSha)

-- A package's selected path is a request-time acquisition witness. Both
-- durable inventories retain only the defining owner and interface digest.
interfaceSeals :: Int -> Decoder s InterfaceSeals
interfaceSeals limit = do
  rows <- vector limit $ do
    array 3
    unit <- text
    moduleName <- text
    when (null unit || null moduleName) (fail "empty native interface owner")
    sha <- nonzeroDigest
    pure ((unit,moduleName),sha)
  unless (strictlyIncreasing (map fst rows)) (fail "native interface owners are not canonical and unique")
  pure (Map.fromDistinctAscList rows)

strictlyIncreasing :: Ord a => [a] -> Bool
strictlyIncreasing values = and (zipWith (<) values (drop 1 values))

identity :: Decoder s SymbolIdentity
identity = do
  array 5
  SymbolIdentity <$> decodeStringCanonical <*> decodeStringCanonical <*> decodeStringCanonical
    <*> decodeStringCanonical <*> optional decodeStringCanonical

runtimeRep :: Decoder s RuntimeRep
runtimeRep = do
  array 2
  tag <- text
  bits <- decodeWordCanonical
  case (tag, bits) of
    ("void", 0) -> pure VoidRep
    ("lifted", 0) -> pure LiftedRefRep
    ("unlifted", 0) -> pure UnliftedRefRep
    ("address", 0) -> pure AddressRep
    ("int", value) | value <= fromIntegral (maxBound :: Word8) -> pure (IntRep (fromIntegral value))
    ("word", value) | value <= fromIntegral (maxBound :: Word8) -> pure (WordRep (fromIntegral value))
    ("float", value) | value <= fromIntegral (maxBound :: Word8) -> pure (FloatRep (fromIntegral value))
    _ -> fail "invalid native runtime representation tag or width"

decodeSignature :: Decoder s Signature
decodeSignature = do
  array 2
  arguments <- vector 65536 runtimeRep
  array 2
  resultTag <- text
  results <- vector 65536 runtimeRep
  contract <- case resultTag of
    "returns" -> pure (Returns results)
    "no_success" | null results -> pure NoSuccess
    "caller_result" | null results -> pure CallerResult
    _ -> fail "invalid native signature result contract"
  pure (Signature arguments contract)

indexGroups :: HomeOwner -> [NativeGroupObservation] -> [HomeOwner] -> InterfaceSeals
  -> InterfaceSeals -> Decoder s (Map.Map Word NativeGroupObservation)
indexGroups owner groups sources packages requirements = do
  let ownerKey (unit, moduleName, _, _, _) = (unit, moduleName)
      sourceKey (unit, moduleName, version, _, _) = (unit, moduleName, version)
      observed = Map.fromList [(nativeGroupOrdinal group,group) | group <- groups]
      binders = concatMap nativeGroupBinders groups
      sourceKeys = map sourceKey sources
      ownerBinders = Set.fromList binders
      sourceMap = Map.fromDistinctAscList (zip sourceKeys sources)
      (ownerUnit, ownerModule, _, _, _) = owner
  unless (length groups == Map.size observed)
    (fail "duplicate native group ordinal")
  unless (all (not . null . nativeGroupBinders) groups
      && all (\binder ->
      symbolUnit binder == T.pack ownerUnit && symbolModule binder == T.pack ownerModule) binders
      && length binders == Set.size ownerBinders)
    (fail "native group binders are empty, foreign, or duplicated")
  unless (strictlyIncreasing sourceKeys) (fail "native source owners are not canonical and unique")
  when (Map.member (ownerKey owner) requirements) (fail "native interface requires itself")
  let globals = concatMap nativeGroupGlobals groups
      sourceUses = Set.fromList [ (unit, moduleName, version)
        | NativeGlobal{nativeImportOwner = SourceImport unit moduleName version _ _} <- globals ]
      packageUses = Set.fromList [ (unit, moduleName)
        | NativeGlobal{nativeImportOwner = PackageImport unit moduleName _ _} <- globals ]
  unless (sourceUses == Map.keysSet sourceMap && packageUses == Map.keysSet packages)
    (fail "unused or missing native source/package owner witness")
  mapM_ (validateGlobal sourceMap packages) globals
  pure observed

validateGlobal :: Map.Map (String, String, String) HomeOwner
  -> InterfaceSeals -> NativeGlobal -> Decoder s ()
validateGlobal sources packages global = case nativeImportOwner global of
  SourceImport unit moduleName version _ binder ->
    case Map.lookup (unit, moduleName, version) sources of
      Just (_, _, sourceVersion, _, _) -> unless
        (version == sourceVersion && binder == nativeIdentity global
          && symbolUnit binder == T.pack unit && symbolModule binder == T.pack moduleName)
        (fail "native source global disagrees with its owner")
      Nothing -> fail "native source global lacks its owner declaration"
  PackageImport unit moduleName sha binder -> validatePackage unit moduleName sha binder
  RetainedImport identityValue _ -> unless (identityValue == nativeIdentity global)
    (fail "native retained global identity mismatch")
  OriginalBindingImport unit moduleName _ _ -> unless
    (not (null unit) && not (null moduleName)
      && symbolUnit (nativeIdentity global) == T.pack unit
      && symbolModule (nativeIdentity global) == T.pack moduleName)
    (fail "native original binding global disagrees with its owner")
  where
    validatePackage unit moduleName sha binder = case Map.lookup (unit, moduleName) packages of
      Just packageSha -> unless (sha == packageSha && binder == nativeIdentity global
          && symbolUnit binder == T.pack unit && symbolModule binder == T.pack moduleName)
        (fail "native package global disagrees with its owner")
      Nothing -> fail "native package global lacks its owner declaration"

requiresDefinition :: NativeGlobal -> Bool
requiresDefinition global = case nativeImportOwner global of
  SourceImport{} -> True
  PackageImport{} -> True
  RetainedImport{} -> False
  OriginalBindingImport{} -> True

array :: Int -> Decoder s ()
array expected = decodeListLenCanonical >>= \actual -> unless (actual == expected) (fail "invalid native census row arity")

text :: Decoder s String
text = T.unpack <$> decodeStringCanonical

vector :: Int -> Decoder s a -> Decoder s [a]
vector limit item = do
  count <- decodeListLenCanonical
  when (count > limit) (fail "native census row count exceeds bound")
  replicateM count item

decodeU32 :: Decoder s Word
decodeU32 = do
  value <- decodeWordCanonical
  when (value > fromIntegral (maxBound :: Word32)) (fail "native ordinal exceeds u32")
  pure value

optional :: Decoder s a -> Decoder s (Maybe a)
optional item = peekTokenType >>= \case
  TypeNull -> decodeNull >> pure Nothing
  _ -> Just <$> item

digest :: Decoder s String
digest = text >>= \value -> if canonicalDigest value
  then pure value else fail "invalid native census SHA256"

nonzeroDigest :: Decoder s String
nonzeroDigest = digest >>= \value -> if value /= zeroDigest
  then pure value else fail "empty native census SHA256"

canonicalDigest :: String -> Bool
canonicalDigest value = length value == 64 && all valid value
  where valid char = (char >= '0' && char <= '9') || (char >= 'a' && char <= 'f')

zeroDigest :: String
zeroDigest = replicate 64 '0'
