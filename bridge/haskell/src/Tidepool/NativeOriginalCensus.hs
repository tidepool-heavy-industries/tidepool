{-# LANGUAGE OverloadedStrings #-}
{-# LANGUAGE RankNTypes #-}

-- | Read-only projection of an already-issued TPHOMEOWNERS v9 certificate.
-- The constructor is private so callers cannot mint or alter native evidence.
module Tidepool.NativeOriginalCensus
  ( OriginalNativeCensus, HomeOwner
  , readOriginalNativeCensus, readOriginalNativeCensusWith, decodeOriginalNativeCensusBody
  , nativeCensusIsComplete, nativeCensusOwner, nativeCensusSourceRequirements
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
  } deriving (Eq, Show)

-- Source imports retain their own exact carrier. A caller cannot pair an
-- observation from one receipt with the source table of another receipt.
nativeCensusSourceRequirements :: OriginalNativeCensus -> [(HomeOwner,Word,SymbolIdentity)]
nativeCensusSourceRequirements census =
  [(owner,ordinal,binder) | group <- censusGroups census, global <- nativeGroupGlobals group
    , NativeSourceImport owner ordinal binder <- [nativeImportOwner global]]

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
  { groupExact :: !ExactOriginalGroup
  , groupGlobals :: ![NativeGlobal]
  , groupBodyDigest :: !BS.ByteString
  , groupSites :: !(Maybe BS.ByteString)
  } deriving (Eq, Show)

nativeGroupExact :: NativeGroupObservation -> ExactOriginalGroup
nativeGroupExact = groupExact

nativeGroupGlobals :: NativeGroupObservation -> [NativeGlobalObservation]
nativeGroupGlobals = groupGlobals

type NativeGlobalObservation = NativeGlobal

data NativeImportObservation
  = NativeSourceImport !HomeOwner Word SymbolIdentity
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
nativeGlobalImport = nativeImportOwner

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
type SourceKey = (String,String,String)
type InterfaceSeals = Map.Map (String, String) String

sourceKey :: HomeOwner -> SourceKey
sourceKey (unit,name,version,_,_) = (unit,name,version)

data NativeGlobal = NativeGlobal
  { nativeIdentity :: !SymbolIdentity
  , nativeRep :: !RuntimeRep
  , nativeSignature :: !(Maybe Signature)
  , nativeEvaluated :: !Bool
  , nativeImportOwner :: !NativeImportObservation
  } deriving (Eq, Show)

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
-- token at ingress and verify strict ordering on the keyed owner tables.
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
  owner@(unit,name,_,_,_) <- homeOwner
  tag <- text
  coverage <- case tag of
    "complete" -> pure Complete
    "selected" | not (null leaves) -> pure Selected
    _ -> fail "invalid HOME coverage"
  sources <- vector 65536 homeOwner
  let keys = map sourceKey sources
  unless (strictlyIncreasing keys) (fail "native source owners are not canonical and unique")
  let sourceOwners = Map.fromDistinctAscList (zip keys sources)
  packages <- interfaceSeals 4096
  _ <- optional nonzeroDigest -- execution-source seal
  requirements <- interfaceSeals 65536
  when (Map.member (unit,name) requirements) (fail "native interface requires itself")
  canonical <- optional nonzeroDigest
  edges <- vector 65536 $ do
    array 2
    (,) <$> decodeU32 <*> vector 65536 (decodeImportOwner sourceOwners)
  unless (length leaves == length edges) (fail "native fragment roster")
  groups <- zipWithM (\edge -> decodeFrame "native fragment" (nativeGroup edge)) edges leaves
  observed <- indexGroups owner groups sourceOwners packages
  pure OriginalNativeCensus
    { censusCoverage = coverage, censusOwner = owner
    , censusGroups = groups, censusObservedGroups = observed
    , censusRequirements = requirements, censusCanonicalCertificate = canonical }

nativeGroup :: (Word,[NativeImportObservation]) -> Decoder s NativeGroupObservation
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
    { groupExact = exact, groupGlobals = globals
    , groupBodyDigest = digestBytes, groupSites = sites }

decodeImportOwner :: Map.Map SourceKey HomeOwner -> Decoder s NativeImportObservation
decodeImportOwner sources = do
  count <- decodeListLenCanonical
  tag <- text
  case (tag, count) of
    ("source", 6) -> do
      unit <- text
      moduleName <- text
      version <- digest
      owner <- maybe (fail "native source global lacks its owner declaration") pure
        (Map.lookup (unit,moduleName,version) sources)
      NativeSourceImport owner <$> decodeU32 <*> identity
    ("retained", 3) -> NativeRetainedImport <$> identity <*> decodeWord64Canonical
    ("package", 5) -> NativePackageImport <$> text <*> text <*> digest <*> identity
    ("original-binding", 5) -> NativeOriginalBindingImport <$> text <*> text <*> artifactBinding <*> artifactBinding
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

indexGroups :: HomeOwner -> [NativeGroupObservation] -> Map.Map SourceKey HomeOwner
  -> InterfaceSeals -> Decoder s (Map.Map Word NativeGroupObservation)
indexGroups (ownerUnit,ownerModule,_,_,_) groups sources packages = do
  let observed = Map.fromList [(nativeGroupOrdinal group,group) | group <- groups]
      binders = concatMap nativeGroupBinders groups
      ownerBinders = Set.fromList binders
  unless (length groups == Map.size observed)
    (fail "duplicate native group ordinal")
  unless (all (not . null . nativeGroupBinders) groups
      && all (\binder ->
      symbolUnit binder == T.pack ownerUnit && symbolModule binder == T.pack ownerModule) binders
      && length binders == Set.size ownerBinders)
    (fail "native group binders are empty, foreign, or duplicated")
  let globals = concatMap nativeGroupGlobals groups
      sourceUses = Set.fromList [sourceKey target
        | NativeGlobal{nativeImportOwner = NativeSourceImport target _ _} <- globals]
      packageUses = Set.fromList [(unit,name)
        | NativeGlobal{nativeImportOwner = NativePackageImport unit name _ _} <- globals]
  unless (sourceUses == Map.keysSet sources && packageUses == Map.keysSet packages)
    (fail "unused or missing native source/package owner witness")
  mapM_ (validateGlobal packages) globals
  pure observed

validateGlobal :: InterfaceSeals -> NativeGlobal -> Decoder s ()
validateGlobal packages global = case nativeImportOwner global of
  NativeSourceImport (unit,name,_,_,_) _ binder ->
    unless (binder == identityValue && ownedBy unit name)
      (fail "native source global disagrees with its owner")
  NativePackageImport unit name sha binder ->
    unless (Map.lookup (unit,name) packages == Just sha && binder == identityValue && ownedBy unit name)
      (fail "native package global disagrees with its owner")
  NativeRetainedImport retained _ -> unless (retained == identityValue)
    (fail "native retained global identity mismatch")
  NativeOriginalBindingImport unit name _ _ -> unless
    (not (null unit) && not (null name) && ownedBy unit name)
    (fail "native original binding global disagrees with its owner")
  where
    identityValue = nativeIdentity global
    ownedBy unit name = symbolUnit identityValue == T.pack unit && symbolModule identityValue == T.pack name

requiresDefinition :: NativeGlobal -> Bool
requiresDefinition global = case nativeImportOwner global of
  NativeSourceImport{} -> True
  NativePackageImport{} -> True
  NativeRetainedImport{} -> False
  NativeOriginalBindingImport{} -> True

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
