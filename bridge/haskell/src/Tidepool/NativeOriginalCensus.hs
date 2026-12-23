{-# LANGUAGE OverloadedStrings #-}
{-# LANGUAGE RankNTypes #-}

-- | Read-only projection of an already-issued TPHOMEOWNERS v8 certificate.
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
import Codec.CBOR.Encoding
import Codec.CBOR.Read (deserialiseFromBytes)
import Codec.CBOR.Write (toStrictByteString)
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
  , censusRequirements :: !(Map.Map (String, String) String)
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
type Package = ((String, String), (FilePath, String))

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

data ParsedCensus = ParsedCensus
  { parsedCoverage :: !Coverage
  , parsedOwner :: !HomeOwner
  , parsedGroups :: ![NativeGroupObservation]
  , parsedSources :: ![HomeOwner]
  , parsedPackages :: ![Package]
  , parsedExecutionSource :: !(Maybe String)
  , parsedRequirements :: ![((String, String), String)]
  , parsedCanonicalCertificate :: !(Maybe String)
  }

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
  case deserialiseFromBytes decodeCensus (BL.fromStrict bytes) of
    Left failure -> fail ("invalid native original census: " ++ show failure)
    Right (remaining, parsed) -> do
      unless (BL.null remaining && encodeCensus parsed == bytes)
        (fail "native original census must be canonical CBOR with no trailing bytes")
      pure (project parsed)

censusByteLimit :: Int
censusByteLimit = 32 * 1024 * 1024

decodeCensus :: Decoder s ParsedCensus
decodeCensus = do
  array 4
  magic <- text
  version <- decodeWord
  unless (magic == "TPHOMEOWNERS" && version == 8) (fail "unsupported TPHOMEOWNERS certificate")
  header <- decodeBytes
  leaves <- vector 65536 decodeBytes
  nested (decodeHeader leaves) header

nested :: (forall r. Decoder r a) -> BS.ByteString -> Decoder s a
nested decoder bytes = case deserialiseFromBytes decoder (BL.fromStrict bytes) of
  Right (remaining, result) | BL.null remaining -> pure result
  Left err -> fail (show err)
  _ -> fail "trailing native fragment evidence"

decodeHeader :: [BS.ByteString] -> Decoder s ParsedCensus
decodeHeader leaves = do
  array 8
  owner <- homeOwner
  tag <- text
  coverage <- case tag of
    "complete" -> pure Complete
    "selected" | not (null leaves) -> pure Selected
    _ -> fail "invalid HOME coverage"
  sources <- vector 65536 homeOwner
  packages <- vector 4096 package
  executionSource <- optional nonzeroDigest
  requirements <- vector 65536 interfaceRequirement
  canonical <- optional nonzeroDigest
  edges <- vector 65536 (array 2 >> ((,) <$> decodeU32 <*> vector 65536 decodeImportOwner))
  unless (length leaves == length edges) (fail "native fragment roster")
  groups <- zipWithM (\edge -> nested (nativeGroup edge)) edges leaves
  validateParsed owner groups sources packages requirements
  pure (ParsedCensus coverage owner groups sources packages executionSource requirements canonical)


nativeGroup :: (Word,[ImportOwner]) -> Decoder s NativeGroupObservation
nativeGroup (selected, imports) = do
  array 5
  ordinal <- decodeU32
  digestBytes <- decodeBytes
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
  NativeGroupObservation exact globals digestBytes <$> optional decodeBytes

decodeImportOwner :: Decoder s ImportOwner
decodeImportOwner = do
  count <- decodeListLen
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
    ("retained", 3) -> RetainedImport <$> identity <*> decodeWord64
    ("package", 5) -> PackageImport <$> text <*> text <*> digest <*> identity
    ("original-binding", 5) -> OriginalBindingImport <$> text <*> text <*> artifactBinding <*> artifactBinding
    _ -> fail "invalid native import owner tag or arity"

artifactBinding :: Decoder s (BS.ByteString,BS.ByteString)
artifactBinding = array 2 >> ((,) <$> bindingDigest <*> bindingDigest)
  where
    bindingDigest = do
      value <- decodeBytes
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

package :: Decoder s Package
package = do
  array 4
  unit <- text
  moduleName <- text
  path <- text
  sha <- digest
  unless (not (null unit) && not (null moduleName) && isAbsolute path)
    (fail "invalid native package witness")
  pure ((unit, moduleName), (path, sha))

interfaceRequirement :: Decoder s ((String, String), String)
interfaceRequirement = do
  array 3
  unit <- text
  moduleName <- text
  sha <- digest
  unless (not (null unit) && not (null moduleName) && sha /= zeroDigest)
    (fail "invalid native interface requirement")
  pure ((unit, moduleName), sha)

identity :: Decoder s SymbolIdentity
identity = do
  array 5
  SymbolIdentity <$> (T.pack <$> text) <*> (T.pack <$> text) <*> (T.pack <$> text)
    <*> (T.pack <$> text) <*> optional (T.pack <$> text)

runtimeRep :: Decoder s RuntimeRep
runtimeRep = do
  array 2
  tag <- text
  bits <- decodeWord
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

validateParsed :: HomeOwner -> [NativeGroupObservation] -> [HomeOwner] -> [Package]
  -> [((String, String), String)] -> Decoder s ()
validateParsed owner groups sources packages requirements = do
  let ownerKey (unit, moduleName, _, _, _) = (unit, moduleName)
      sourceKey (unit, moduleName, version, _, _) = (unit, moduleName, version)
      ordinals = map nativeGroupOrdinal groups
      binders = concatMap nativeGroupBinders groups
      sourceKeys = map sourceKey sources
      packageKeys = map fst packages
      requirementKeys = map fst requirements
      ownerBinders = Set.fromList binders
      sourceMap = Map.fromList [(sourceKey source, source) | source <- sources]
      packageMap = Map.fromList packages
      (ownerUnit, ownerModule, _, _, _) = owner
      isSorted values = and (zipWith (<) values (drop 1 values))
  unless (length ordinals == Set.size (Set.fromList ordinals))
    (fail "duplicate native group ordinal")
  unless (all (not . null . nativeGroupBinders) groups
      && all (\binder ->
      symbolUnit binder == T.pack ownerUnit && symbolModule binder == T.pack ownerModule) binders
      && length binders == Set.size ownerBinders)
    (fail "native group binders are empty, foreign, or duplicated")
  unless (isSorted sourceKeys && length sourceKeys == Set.size (Set.fromList sourceKeys))
    (fail "native source owners are not canonical and unique")
  unless (isSorted packageKeys && length packageKeys == Set.size (Set.fromList packageKeys))
    (fail "native package owners are not canonical and unique")
  unless (isSorted requirementKeys && length requirementKeys == Set.size (Set.fromList requirementKeys)
      && all (/= ownerKey owner) requirementKeys)
    (fail "native interface requirements are not canonical")
  let globals = concatMap nativeGroupGlobals groups
      sourceUses = Set.fromList [ (unit, moduleName, version)
        | NativeGlobal{nativeImportOwner = SourceImport unit moduleName version _ _} <- globals ]
      packageUses = Set.fromList [ (unit, moduleName)
        | NativeGlobal{nativeImportOwner = PackageImport unit moduleName _ _} <- globals ]
  unless (sourceUses == Map.keysSet sourceMap && packageUses == Map.keysSet packageMap)
    (fail "unused or missing native source/package owner witness")
  mapM_ (validateGlobal sourceMap packageMap) globals

validateGlobal :: Map.Map (String, String, String) HomeOwner
  -> Map.Map (String, String) (FilePath, String) -> NativeGlobal -> Decoder s ()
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
      Just (_, packageSha) -> unless (sha == packageSha && binder == nativeIdentity global
          && symbolUnit binder == T.pack unit && symbolModule binder == T.pack moduleName)
        (fail "native package global disagrees with its owner")
      Nothing -> fail "native package global lacks its owner declaration"

project :: ParsedCensus -> OriginalNativeCensus
project parsed =
  let groups = parsedGroups parsed
  in OriginalNativeCensus
  { censusCoverage = parsedCoverage parsed
  , censusOwner = parsedOwner parsed
  , censusGroups = groups
  , censusObservedGroups = Map.fromList [(nativeGroupOrdinal group,group) | group <- groups]
  , censusRequirements = Map.fromList (parsedRequirements parsed)
  , censusCanonicalCertificate = parsedCanonicalCertificate parsed
  , censusSourceOwners = parsedSources parsed
  }

requiresDefinition :: NativeGlobal -> Bool
requiresDefinition global = case nativeImportOwner global of
  SourceImport{} -> True
  PackageImport{} -> True
  RetainedImport{} -> False
  OriginalBindingImport{} -> True

encodeCensus :: ParsedCensus -> BS.ByteString
encodeCensus parsed = toStrictByteString $ encodeListLen 4
  <> encodeString "TPHOMEOWNERS" <> encodeWord 8
  <> encodeBytes (toStrictByteString header)
  <> encodeList (map (encodeBytes . toStrictByteString . encodeFragment) (parsedGroups parsed))
  where
    header = encodeListLen 8
      <> encodeHome (parsedOwner parsed)
      <> encodeString (case parsedCoverage parsed of
           Complete -> "complete"
           Selected -> "selected")
      <> encodeList (map encodeHome (parsedSources parsed))
      <> encodeList (map encodePackage (parsedPackages parsed))
      <> encodeMaybe encodeText (parsedExecutionSource parsed)
      <> encodeList (map encodeRequirement (parsedRequirements parsed))
      <> encodeMaybe encodeText (parsedCanonicalCertificate parsed)
      <> encodeList (map encodeEdges (parsedGroups parsed))
    encodeEdges group = encodeListLen 2 <> encodeWord (nativeGroupOrdinal group)
      <> encodeList (map (encodeImport . nativeImportOwner) (nativeGroupGlobals group))
    encodeFragment group = encodeListLen 5
      <> encodeWord (nativeGroupOrdinal group)
      <> encodeBytes (groupBodyDigest group)
      <> encodeList (map encodeIdentity (nativeGroupBinders group))
      <> encodeList (map encodeSlot (nativeGroupGlobals group))
      <> encodeMaybe encodeBytes (groupSites group)
    encodeSlot global = encodeListLen 4 <> encodeIdentity (nativeIdentity global)
      <> encodeRep (nativeRep global) <> maybe encodeNull encodeSignature (nativeSignature global)
      <> encodeBool (nativeEvaluated global)

encodeImport :: ImportOwner -> Encoding
encodeImport owner = case owner of
  SourceImport unit moduleName version ordinal binder -> encodeListLen 6 <> encodeString "source"
    <> encodeText unit <> encodeText moduleName <> encodeText version
    <> encodeWord (fromIntegral ordinal) <> encodeIdentity binder
  RetainedImport binder generation -> encodeListLen 3 <> encodeString "retained"
    <> encodeIdentity binder <> encodeWord64 generation
  PackageImport unit moduleName sha binder -> encodeListLen 5 <> encodeString "package"
    <> encodeText unit <> encodeText moduleName <> encodeText sha <> encodeIdentity binder
  OriginalBindingImport unit moduleName interface original -> encodeListLen 5 <> encodeString "original-binding"
    <> encodeText unit <> encodeText moduleName <> encodeBinding interface <> encodeBinding original
  where
    encodeBinding (artifact,selection) = encodeListLen 2 <> encodeBytes artifact <> encodeBytes selection

encodeHome :: HomeOwner -> Encoding
encodeHome (unit, moduleName, version, interfaceSha, productSha) = encodeListLen 5
  <> encodeText unit <> encodeText moduleName <> encodeText version
  <> encodeText interfaceSha <> encodeText productSha

encodePackage :: Package -> Encoding
encodePackage ((unit, moduleName), (path, sha)) = encodeListLen 4
  <> encodeText unit <> encodeText moduleName <> encodeText path <> encodeText sha

encodeRequirement :: ((String, String), String) -> Encoding
encodeRequirement ((unit, moduleName), sha) = encodeListLen 3
  <> encodeText unit <> encodeText moduleName <> encodeText sha

encodeIdentity :: SymbolIdentity -> Encoding
encodeIdentity identityValue = encodeListLen 5
  <> encodeString (symbolUnit identityValue) <> encodeString (symbolModule identityValue)
  <> encodeString (symbolNamespace identityValue) <> encodeString (symbolOccurrence identityValue)
  <> maybe encodeNull encodeString (symbolRecordParent identityValue)

encodeRep :: RuntimeRep -> Encoding
encodeRep rep = encodeListLen 2 <> encodeString tag <> encodeWord bits
  where
    (tag, bits) = case rep of
      VoidRep -> ("void", 0)
      LiftedRefRep -> ("lifted", 0)
      UnliftedRefRep -> ("unlifted", 0)
      AddressRep -> ("address", 0)
      IntRep width -> ("int", fromIntegral width)
      WordRep width -> ("word", fromIntegral width)
      FloatRep width -> ("float", fromIntegral width)

encodeSignature :: Signature -> Encoding
encodeSignature signature = encodeListLen 2
  <> encodeList (map encodeRep (signatureArguments signature))
  <> encodeListLen 2 <> encodeString tag <> encodeList (map encodeRep results)
  where
    (tag, results) = case signatureResults signature of
      Returns reps -> ("returns", reps)
      NoSuccess -> ("no_success", [])
      CallerResult -> ("caller_result", [])

encodeList :: [Encoding] -> Encoding
encodeList values = encodeListLen (fromIntegral (length values)) <> mconcat values

encodeMaybe :: (a -> Encoding) -> Maybe a -> Encoding
encodeMaybe _ Nothing = encodeNull
encodeMaybe render (Just value) = render value

array :: Int -> Decoder s ()
array expected = decodeListLen >>= \actual -> unless (actual == expected) (fail "invalid native census row arity")

text :: Decoder s String
text = T.unpack <$> decodeString

vector :: Int -> Decoder s a -> Decoder s [a]
vector limit item = do
  count <- decodeListLen
  when (count > limit) (fail "native census row count exceeds bound")
  replicateM count item

decodeU32 :: Decoder s Word
decodeU32 = do
  value <- decodeWord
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

encodeText :: String -> Encoding
encodeText = encodeString . T.pack
