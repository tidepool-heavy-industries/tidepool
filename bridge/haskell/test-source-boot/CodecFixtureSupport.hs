-- Structural fixtures and observations come from the production codecs.
-- This adapter has no compiler capture or execution-admission operation.
module CodecFixtureSupport
  ( CandidateCodecCase(..), writeCandidateCodecFixture
  , PurposeCodecCase(..), readPurposeCodecFixture, readRequestTypesCodecFixture
  , ReceiptCodecFacts(..), readReceiptCodecFacts
  , CodecImportOwner(..), CertificateCodecFacts(..), readCertificateCodecFacts, readSegmentItemCodecFacts
  , CompilerInputCodecFacts(..), readCompilerInputCodecFacts
  , ScopeCodecFixture, ScopeCodecField(..), ScopeCodecAcquisition(..), readScopeCodecFixture
  , scopeCodecField, replaceScopeCodecField, scopeCodecAcquisition
  , replaceScopeCodecAcquisition, scopeCodecTerm
  , readCodecTerm, readFragmentBodies, readPortableRows, readUnofferedModuleProducts, WorldProductCoverage(..), readUnofferedWorldProducts
  ) where

import Codec.CBOR.Read (deserialiseFromBytes)
import Codec.CBOR.Term (Term(..), decodeTerm, encodeTerm)
import Codec.CBOR.Write (toStrictByteString)
import Control.Monad (unless)
import Crypto.Hash.SHA256 qualified as SHA
import Data.ByteString qualified as BS
import Data.ByteString.Lazy qualified as BSL
import Data.Map.Strict qualified as Map
import Data.Set qualified as Set
import Data.Text qualified as T
import Data.Word (Word32, Word64)
import Tidepool.Test.CandidateCodec (CandidateCodecCase(..), writeCandidateCodecFixture)
import Tidepool.Test.FixturePacket (issueCodecFixturePacket)
import System.FilePath ((</>))
import System.IO (IOMode(ReadMode), withBinaryFile)
import Tidepool.ExecutionSchema (SymbolIdentity(..))
import Tidepool.CheckedCell (RequestHelperRecipe(..))
import Tidepool.ExactScope (ExactScope, readExactScope)

-- Read the production decoder first, then retain every envelope field for
-- targeted mutations. This is one structural adapter, not an authority issuer;
-- published-original selections must survive unrelated evidence mutations.
data ScopeCodecFixture = ScopeCodecFixture
  { codecScopeMagic :: Term
  , codecScopeVersion :: Term
  , codecScopeSemantic :: Term
  , codecScopeProducer :: Term
  , codecScopeInterfaces :: Term
  , codecScopeLexical :: Term
  , codecScopeProducts :: Term
  , codecScopeExecution :: Term
  , codecScopePurpose :: Term
  , codecScopePublished :: Term
  , codecScopeAcquisition :: Term
  , codecScopeOriginalResolutions :: Term
  , codecScopeHistoricalGroups :: Term
  }

data ScopeCodecField
  = ScopeCodecVersion
  | ScopeCodecInterfaces
  | ScopeCodecNativeProducts
  | ScopeCodecExecution
  | ScopeCodecPurpose
  | ScopeCodecAcquisition
  | ScopeCodecOriginalResolutions
  | ScopeCodecHistoricalGroups

data ScopeCodecAcquisition
  = FreshCodecInputs
  | ContinueCodecOriginals Term Term
  deriving (Eq,Show)

readScopeCodecFixture :: FilePath -> IO (ExactScope, ScopeCodecFixture)
readScopeCodecFixture path = do
  scope <- readExactScope path >>= either fail pure
  term <- readCodecTerm path
  fixture <- case term of
    TList [magic,version,semantic,producer,interfaces,lexical,products,execution,purpose,published,acquisition,resolutions,historical] ->
      pure (ScopeCodecFixture magic version semantic producer interfaces lexical products execution purpose published acquisition resolutions historical)
    _ -> fail "production-admitted exact scope needs a current mutation adapter"
  pure (scope,fixture)

scopeCodecField :: ScopeCodecField -> ScopeCodecFixture -> Term
scopeCodecField field fixture = case field of
  ScopeCodecVersion -> codecScopeVersion fixture
  ScopeCodecInterfaces -> codecScopeInterfaces fixture
  ScopeCodecNativeProducts -> codecScopeProducts fixture
  ScopeCodecExecution -> codecScopeExecution fixture
  ScopeCodecPurpose -> codecScopePurpose fixture
  ScopeCodecAcquisition -> codecScopeAcquisition fixture
  ScopeCodecOriginalResolutions -> codecScopeOriginalResolutions fixture
  ScopeCodecHistoricalGroups -> codecScopeHistoricalGroups fixture

replaceScopeCodecField :: ScopeCodecField -> Term -> ScopeCodecFixture -> ScopeCodecFixture
replaceScopeCodecField field value fixture = case field of
  ScopeCodecVersion -> fixture {codecScopeVersion=value}
  ScopeCodecInterfaces -> fixture {codecScopeInterfaces=value}
  ScopeCodecNativeProducts -> fixture {codecScopeProducts=value}
  ScopeCodecExecution -> fixture {codecScopeExecution=value}
  ScopeCodecPurpose -> fixture {codecScopePurpose=value}
  ScopeCodecAcquisition -> fixture {codecScopeAcquisition=value}
  ScopeCodecOriginalResolutions -> fixture {codecScopeOriginalResolutions=value}
  ScopeCodecHistoricalGroups -> fixture {codecScopeHistoricalGroups=value}

scopeCodecAcquisition :: ScopeCodecFixture -> Maybe ScopeCodecAcquisition
scopeCodecAcquisition fixture = case codecScopeAcquisition fixture of
  TList [TString tag] | tag == T.pack "fresh-files" -> Just FreshCodecInputs
  TList [TString tag,arenas,images] | tag == T.pack "continue-originals" ->
    Just (ContinueCodecOriginals arenas images)
  _ -> Nothing

replaceScopeCodecAcquisition :: ScopeCodecAcquisition -> ScopeCodecFixture -> ScopeCodecFixture
replaceScopeCodecAcquisition acquisition fixture = fixture
  { codecScopeAcquisition=case acquisition of
      FreshCodecInputs -> TList [text "fresh-files"]
      ContinueCodecOriginals arenas images -> TList [text "continue-originals",arenas,images]
  }

scopeCodecTerm :: ScopeCodecFixture -> Term
scopeCodecTerm fixture = TList $
  [ codecScopeMagic fixture, codecScopeVersion fixture, codecScopeSemantic fixture
  , codecScopeProducer fixture, codecScopeInterfaces fixture, codecScopeLexical fixture
  , codecScopeProducts fixture, codecScopeExecution fixture, codecScopePurpose fixture
  , codecScopePublished fixture, codecScopeAcquisition fixture, codecScopeOriginalResolutions fixture
  , codecScopeHistoricalGroups fixture ]

data PurposeCodecCase
  = CodecInspectionPurpose

readPurposeCodecFixture :: FilePath -> [FilePath] -> PurposeCodecCase -> IO Term
readPurposeCodecFixture work includes purpose = do
  let (name, signature) = case purpose of
        CodecInspectionPurpose -> ("inspection", TNull)
  path <- codecRequest work "purpose.cbor" "purpose" [text name,TList (map text includes),signature]
  readCodecTerm path

readRequestTypesCodecFixture
  :: FilePath -> BS.ByteString -> RequestHelperRecipe -> Maybe BS.ByteString -> IO Term
readRequestTypesCodecFixture work signatures recipe inner = do
  let name = case recipe of NoRequestHelpers -> "none"; ActorReplyHelpers -> "actor-reply"
  path <- codecRequest work "purpose.cbor" "request_types"
    [TBytes signatures,text name,maybe TNull TBytes inner]
  readCodecTerm path

data ReceiptCodecFacts = ReceiptCodecFacts
  { codecReceiptSource :: FilePath
  , codecReceiptCacheSafe :: Bool
  , codecReceiptSourceSelected :: [(String,String)]
  , codecReceiptNativeReady :: [(String,String)]
  } deriving (Eq,Show)

readReceiptCodecFacts :: FilePath -> FilePath -> IO ReceiptCodecFacts
readReceiptCodecFacts work path = readFacts work "receipt_facts" [text path] $ \term -> do
  fields <- closedMap ["source_path","cache_safe","source_selected","native_ready"] term
  ReceiptCodecFacts <$> field fields "source_path" string
    <*> field fields "cache_safe" boolean
    <*> field fields "source_selected" (array owner)
    <*> field fields "native_ready" (array owner)

data CodecImportOwner
  = CodecSourceOwner String String (Maybe String) Word32 SymbolIdentity
  | CodecRetainedOwner SymbolIdentity Word64
  | CodecPackageOwner String String String SymbolIdentity
  deriving (Eq,Show)

data CertificateCodecFacts = CertificateCodecFacts
  { codecCertificateOwners :: [CodecImportOwner]
  , codecCertificatePackages :: [(String,String,FilePath,String)]
  , codecCertificateModules :: [(String,String,[Word32])]
  , codecCertificateTargets :: [(String,[Int])]
  , codecCertificateGlobalSeals :: [String]
  , codecCertificateModuleReferences :: [(String,String,[(Word32,[Int])])]
  } deriving (Eq,Show)

readCertificateCodecFacts :: FilePath -> FilePath -> IO CertificateCodecFacts
readCertificateCodecFacts = readProductCodecFacts "certificate_facts"

readSegmentItemCodecFacts :: FilePath -> FilePath -> IO CertificateCodecFacts
readSegmentItemCodecFacts = readProductCodecFacts "segment_item_facts"

readProductCodecFacts :: String -> FilePath -> FilePath -> IO CertificateCodecFacts
readProductCodecFacts operation work path = readFacts work operation [text path] $ \term -> do
  fields <- closedMap ["owners","packages","modules","targets","global_sha256","module_references"] term
  CertificateCodecFacts <$> field fields "owners" (array importOwner)
    <*> field fields "packages" (array packageFact)
    <*> field fields "modules" (array moduleFact)
    <*> field fields "targets" (array targetFact)
    <*> field fields "global_sha256" (array digestString)
    <*> field fields "module_references" (array moduleReferences)
  where
    packageFact term = do
      fields <- closedMap ["unit","module","interface_path","interface_sha256"] term
      (,,,) <$> field fields "unit" string <*> field fields "module" string
        <*> field fields "interface_path" string <*> field fields "interface_sha256" digestString
    targetFact term = do
      fields <- closedMap ["name","references"] term
      (,) <$> field fields "name" string <*> field fields "references" (array natural)
    moduleFact term = do
      fields <- closedMap ["unit","module","ordinals"] term
      (,,) <$> field fields "unit" string <*> field fields "module" string
        <*> field fields "ordinals" (array natural)
    moduleReferences term = do
      fields <- closedMap ["unit","module","groups"] term
      (,,) <$> field fields "unit" string <*> field fields "module" string
        <*> field fields "groups" (array groupReferences)
    groupReferences term = do
      fields <- closedMap ["ordinal","references"] term
      (,) <$> field fields "ordinal" natural <*> field fields "references" (array natural)

data CompilerInputCodecFacts
  = CodecCheckedInputs [((String,String),[(String,String)])] [(String,String)]
  | CodecUnsupportedBoot String String
  | CodecUnsupportedWired String String String String
  deriving (Eq,Show)

readCompilerInputCodecFacts :: FilePath -> FilePath -> FilePath -> IO (CompilerInputCodecFacts,String)
readCompilerInputCodecFacts work proof evidence = readFacts work "input_facts" [text proof,text evidence] $ \term -> do
  category <- named "category" term >>= string
  bodySeal <- named "body_sha256" term >>= digestString
  facts <- case category of
    "checked" -> do
      fields <- closedMap ["category","direct","closure","body_sha256"] term
      CodecCheckedInputs <$> field fields "direct" (array direct)
        <*> field fields "closure" (array owner)
    "unsupported-boot" -> do
      fields <- closedMap ["category","unit","module","body_sha256"] term
      CodecUnsupportedBoot <$> field fields "unit" string <*> field fields "module" string
    "unsupported-wired" -> do
      fields <- closedMap ["category","unit","module","imported_unit","imported_module","body_sha256"] term
      CodecUnsupportedWired <$> field fields "unit" string <*> field fields "module" string
        <*> field fields "imported_unit" string <*> field fields "imported_module" string
    _ -> Left "another compiler input observation category"
  pure (facts,bodySeal)
  where
    direct term = do
      fields <- closedMap ["owner","packages"] term
      (,) <$> field fields "owner" owner <*> field fields "packages" (array owner)

codecRequest :: FilePath -> FilePath -> String -> [Term] -> IO FilePath
codecRequest work output operation arguments = issueCodecFixturePacket work output
  (toStrictByteString (encodeTerm (TList [text "TPCODECFIXTURE1",text operation,TList arguments])))

readFacts :: FilePath -> String -> [Term] -> (Term -> Either String a) -> IO a
readFacts work operation arguments decode = do
  path <- codecRequest work "facts.cbor" operation arguments
  envelope <- readCodecTerm path
  case envelope of
    TList [TString "TPCODECFACTS1",TString actual, facts] | actual == T.pack operation ->
      either (fail . ("invalid typed codec observation: " ++)) pure (decode facts)
    _ -> fail "another typed codec observation envelope"

readCodecTerm :: FilePath -> IO Term
readCodecTerm path = do
  let limit = 64 * 1024 * 1024
  bytes <- withBinaryFile path ReadMode (\handle -> BS.hGet handle (limit + 1))
  unless (BS.length bytes <= limit) (fail "codec fixture exceeds observation bound")
  case deserialiseFromBytes decodeTerm (BSL.fromStrict bytes) of
    Right (remaining,term) | BSL.null remaining -> pure term
    Left reason -> fail ("invalid codec fixture CBOR: " ++ show reason)
    _ -> fail "codec fixture has trailing CBOR bytes"

data WorldProductCoverage = CompleteWorldModule | SelectedWorldGroups
  deriving (Eq,Show)

-- Comparisons against ordinary archives require complete module products.
readUnofferedModuleProducts :: FilePath -> IO [(BS.ByteString, Term)]
readUnofferedModuleProducts directory = readUnofferedWorldProducts directory >>= mapM complete
  where
    complete (CompleteWorldModule,body,row) = pure (body,row)
    complete (SelectedWorldGroups,_,_) = fail "selected World groups cannot stand in for a complete module"

-- Independent observer of the sparse manifest. Rebuild the canonical
-- singleton only where a test compares compiler-issued product seals.
readUnofferedWorldProducts :: FilePath -> IO [(WorldProductCoverage, BS.ByteString, Term)]
readUnofferedWorldProducts directory = do
  manifest <- readCodecTerm (directory </> "module-product-manifest.cbor")
  bodies <- readFragmentBodies directory
  readFragmentInventory manifest bodies

readPortableRows :: FilePath -> IO [Term]
readPortableRows path = do
  archive <- readCodecTerm path
  case archive of
    TList [TString "TPFRAGARCH",TInt 1,TList [TString "portable",TBytes manifest,TBytes pack]] -> do
      entries <- unpack manifest
      bodies <- unpack pack >>= fragmentBodies
      readFragmentInventory entries bodies >>= mapM complete
    _ -> fail "expected a portable fragment archive"
  where
    unpack bytes = case deserialiseFromBytes decodeTerm (BSL.fromStrict bytes) of
      Right (remaining,term) | BSL.null remaining -> pure term
      _ -> fail "malformed archive member"
    complete (CompleteWorldModule,_,row) = pure row
    complete _ = fail "portable archive included selected support"

readFragmentInventory :: Term -> [BS.ByteString] -> IO [(WorldProductCoverage,BS.ByteString,Term)]
readFragmentInventory manifest bodies = do
  let index = Map.fromList [(SHA.hash body,body) | body <- bodies]
  unless (Map.size index == length bodies) (fail "duplicate fragment pack body")
  case manifest of
    TList [TString "TPFRAGMAN",TInt 1,TList entries] -> do
      pairs <- mapM (readRow index) entries
      let firstRefs _ [] = []
          firstRefs seen (x:xs)
            | Set.member x seen = firstRefs seen xs
            | otherwise = x:firstRefs (Set.insert x seen) xs
      unless (map SHA.hash bodies == firstRefs Set.empty (concatMap snd pairs))
        (fail "unoffered pack differs from first-reference order")
      pure (map fst pairs)
    _ -> fail "unoffered stage needs a fragment manifest"
  where
    readRow index (TList [TString unit,TString name,TString coverage,TList [TInt size,TBytes digest],TList refs]) = do
      (kind,tag) <- case coverage of
        "complete" -> pure (CompleteWorldModule,"TPMOD")
        "selected" | not (null refs) -> pure (SelectedWorldGroups,"TPSLICE")
        _ -> fail "invalid fragment coverage"
      iface <- readBody index size digest
      groups <- mapM (readGroup index) refs
      let row = TList [TString unit,TString name,TBytes iface,TList (map (TBytes . fst) groups)]
          body = toStrictByteString (encodeTerm (TList [TString tag,TInt 1,TList [row]]))
      pure ((kind,body,row),digest:map snd groups)
    readRow _ _ = fail "malformed fragment manifest row"
    readGroup index (TList [TInt ordinal,TInt size,TBytes digest]) = do
      body <- readBody index size digest
      case deserialiseFromBytes decodeTerm (BSL.fromStrict body) of
        Right (rest,TList (TString "TPGRP":TInt 2:TInt issued:_))
          | BSL.null rest, issued == ordinal -> pure (body,digest)
        _ -> fail "projected group differs from manifest ordinal"
    readGroup _ _ = fail "invalid projected group reference"
    readBody index size digest = case Map.lookup digest index of
      Just body | BS.length body == size -> pure body
      _ -> fail "missing fragment or wrong body length"

readFragmentBodies :: FilePath -> IO [BS.ByteString]
readFragmentBodies directory = readCodecTerm (directory </> "module-product-pack.cbor") >>= fragmentBodies

fragmentBodies :: Term -> IO [BS.ByteString]
fragmentBodies pack = case pack of
    TList [TString "TPFRAGPACK",TInt 1,TList bodies] -> mapM body bodies
    _ -> fail "expected fragment pack"
  where
    body (TBytes bytes) = pure bytes
    body _ = fail "invalid pack body"

text :: String -> Term
text = TString . T.pack

closedMap :: [T.Text] -> Term -> Either String (Map.Map T.Text Term)
closedMap keys (TMap rows) = do
  pairs <- mapM (\case (TString key,value) -> Right (key,value); _ -> Left "non-text observation field") rows
  let fields = Map.fromList pairs
  unless (length pairs == Map.size fields && Map.keysSet fields == Set.fromList keys)
    (Left "invalid observation fields")
  pure fields
closedMap _ _ = Left "observation is not a named record"

named :: T.Text -> Term -> Either String Term
named key (TMap rows) = case [value | (TString actual,value) <- rows, actual == key] of
  [value] -> Right value
  _ -> Left "missing or repeated observation discriminator"
named _ _ = Left "observation is not a named record"

field :: Map.Map T.Text Term -> T.Text -> (Term -> Either String a) -> Either String a
field fields key decode = maybe (Left "missing observation field") decode (Map.lookup key fields)

string :: Term -> Either String String
string (TString value) = Right (T.unpack value)
string _ = Left "observation text expected"

digestString :: Term -> Either String String
digestString term = do
  value <- string term
  unless (length value == 64 && all (`elem` (['0'..'9'] ++ ['a'..'f'])) value)
    (Left "observation digest expected")
  pure value

boolean :: Term -> Either String Bool
boolean (TBool value) = Right value
boolean _ = Left "observation boolean expected"

array :: (Term -> Either String a) -> Term -> Either String [a]
array decode (TList values) = mapM decode values
array _ _ = Left "observation array expected"

natural :: forall a. (Integral a, Bounded a) => Term -> Either String a
natural term = do
  value <- case term of TInt number -> Right (toInteger number); TInteger number -> Right number; _ -> Left "observation integer expected"
  if value >= 0 && value <= toInteger (maxBound :: a)
    then Right (fromInteger value) else Left "observation integer out of range"

owner :: Term -> Either String (String,String)
owner term = do
  fields <- closedMap ["unit","module"] term
  (,) <$> field fields "unit" string <*> field fields "module" string

identity :: Term -> Either String SymbolIdentity
identity term = do
  fields <- closedMap ["unit","module","namespace","occurrence","record_parent"] term
  SymbolIdentity <$> field fields "unit" textField <*> field fields "module" textField
    <*> field fields "namespace" textField <*> field fields "occurrence" textField
    <*> field fields "record_parent" (optional textField)
  where textField value = T.pack <$> string value

optional :: (Term -> Either String a) -> Term -> Either String (Maybe a)
optional _ TNull = Right Nothing
optional decode value = Just <$> decode value

importOwner :: Term -> Either String CodecImportOwner
importOwner term = do
  kind <- named "kind" term >>= string
  case kind of
    "source" -> do
      fields <- closedMap ["kind","unit","module","version","ordinal","binder"] term
      CodecSourceOwner <$> field fields "unit" string <*> field fields "module" string
        <*> field fields "version" (optional string) <*> field fields "ordinal" natural
        <*> field fields "binder" identity
    "retained" -> do
      fields <- closedMap ["kind","binder","generation"] term
      CodecRetainedOwner <$> field fields "binder" identity <*> field fields "generation" natural
    "package" -> do
      fields <- closedMap ["kind","unit","module","interface_sha256","binder"] term
      CodecPackageOwner <$> field fields "unit" string <*> field fields "module" string
        <*> field fields "interface_sha256" digestString <*> field fields "binder" identity
    _ -> Left "another import owner observation category"
