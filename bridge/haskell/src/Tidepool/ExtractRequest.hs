{-# LANGUAGE PatternSynonyms #-}

-- | Versioned request protocol between the Rust launcher and the Haskell
-- compiler worker. The worker receives domain fields, not command-line
-- options; CLI compatibility is owned by the launcher layer.
module Tidepool.ExtractRequest
  ( CompileWorkload(..)
  , ExactInputsRequest(..), ExactInputsAcquisition(..), validExactInputsRequest
  , WorldQueryRequest(..), WorldQueryQuestion(..), WorldPublicQuestion(..), WorldObservationQuery(..), publicQuestionInspection, publicQuestionIsType
  , WorldCellRecipe(..), encodeWorldEnvironment, WorldCellOperandRequest(..), WorldCellSyntax(..), WorldCellPlanRequest(..), WorldCellPrepareRequest(..), PlannedCellSlot(..)
  , EnsureExactInputsOutcome(..), ExactInputsRejection(..), WorldResidency(..), WorldNonRetentionReason(..), WorldAcquisitionMiss(..), encodeEnsureExactInputsOutcomeWithin
  , RequestField(..)
  , InspectionRequest(..)
  , StructuredInspection(..)
  , ExactNameInspection(..)
  , StructuredNameScope(..)
  , StructuredNameNamespace(..)
  , InspectionProvenance(..)
  , RequestDirectory(ProcessDirectory), requestWorkingDirectory, resolveRequestPath
  , WorkerRequest(..)
  , RequestOperation(..)
  , RequestShapeError(..), RequiredRequestField(..)
  , AdmittedWorkerRequest, RequestOptions(..)
  , AdmittedRequestOperation
      (AdmittedEnsureExactInputs, AdmittedWorldQuery, AdmittedWorldCellPlan, AdmittedWorldCellPrepare
      , AdmittedSource, AdmittedTurn, AdmittedActivationPreview, AdmittedClassification, AdmittedInspection
      , AdmittedCellPlan, AdmittedSourceCheck, AdmittedDeclaration)
  , SourceRequest, sourceInput, sourceAdditionalInputs
  , SourceProductRequest, sourceProductSource, sourceProductOutput
  , SourceOutput, SourceOutputKind(..), sourceOutputKind, sourceOutputDirectory, sourceOutputTargets
  , admittedOutputDirectory, admittedTurnTemplates
  , TurnRequest, turnSourceRequest, turnOutput, turnVerdict, turnTemplates, turnOutputDirectory
  , ClassificationRequest, classificationSources, classificationOutput, classificationOutputDirectory
  , InspectionPayload, inspectionInputs, inspectionOutput, inspectionBatch, inspectionStrict, inspectionOutputDirectory
  , CellRequest, cellSourceRequest, cellTemplate, cellOutput, cellTemplates, cellOutputDirectory
  , RequestSourceRole(..), admittedSourceFiles, traverseAdmittedSources
  , admitWorkerRequest, admittedRequestOptions, admittedRequestOperation, requestOperation
  , validateRequestShape
  , workerRequestFromArgv, workerRequestFromBytes, maxWorkerArgvBytes
  , workerArgv
  , workerRequestFlag
  ) where

import qualified Data.ByteString as BS
import qualified Data.ByteString.Lazy as LBS
import Data.List.NonEmpty (NonEmpty(..))
import qualified Data.Set as Set
import qualified Data.Map.Strict as Map
import Data.Map.Strict (Map)
import qualified Data.Text as T
import qualified Data.Text.Encoding as TE
import qualified Data.Text.Lazy as LT
import qualified Data.Text.Lazy.Encoding as LTE
import Data.Bits ((.|.), shiftL, shiftR)
import Data.Char (digitToInt, isHexDigit)
import System.FilePath (isAbsolute, (</>))
import Data.Word (Word32, Word64, Word8)
import Tidepool.ExecutionSchema (SymbolIdentity(..))

data CompileWorkload = Foreground | Preparation deriving (Eq, Show)

-- References remain transport data until their issuing owners admit them.
data ExactInputsRequest = ExactInputsRequest String ExactInputsAcquisition
  deriving (Eq, Show)

data ExactInputsAcquisition
  = ResidentExactInputs String
  | CompleteExactInputs FilePath
  | SuccessorExactInputs String String FilePath
  deriving (Eq, Show)

validExactInputsRequest :: ExactInputsRequest -> Bool
validExactInputsRequest (ExactInputsRequest root acquisition) = valid root && case acquisition of
  ResidentExactInputs reference -> validWorldRealizationReference reference
  CompleteExactInputs manifest -> validReference manifest
  SuccessorExactInputs predecessor reference manifest ->
    valid predecessor && validWorldRealizationReference reference && validReference manifest
  where valid = validWorldIdentity

-- Inspect only the fixed nonce plus at most twenty decimal digits. This
-- grammar check stays bounded even for an unfinished transport reference.
validWorldRealizationReference :: String -> Bool
validWorldRealizationReference value = case splitAt 64 value of
  (nonce,'.':suffix) | validWorldIdentity nonce -> case splitAt 21 suffix of
    (digits,_) | length digits > 20 -> False
    (digits,[]) -> case reads digits :: [(Word64,String)] of
      [(unique,"")] -> show unique == digits
      _ -> False
    _ -> False
  _ -> False

validWorldIdentity :: String -> Bool
validWorldIdentity value = length value == 64 && all (\c -> c >= '0' && c <= '9' || c >= 'a' && c <= 'f') value

validReference :: String -> Bool
validReference value = not (null value) && '\0' `notElem` value

data WorldPublicQuestion
  = WorldPublicInfo StructuredInspection
  | WorldPublicType StructuredInspection
  deriving (Eq, Show)

data WorldQueryQuestion
  = WorldPublicModuleQuery WorldPublicQuestion
  | WorldScopedQuery WorldObservationQuery
  deriving (Eq, Show)

data WorldQueryRequest = WorldQueryRequest
  { worldQueryIdentity :: String
  , worldQueryRealization :: String
  , worldQueryQuestion :: WorldQueryQuestion
  , worldQueryOutput :: FilePath
  } deriving (Eq, Show)

publicQuestionInspection :: WorldPublicQuestion -> StructuredInspection
publicQuestionInspection (WorldPublicInfo query) = query
publicQuestionInspection (WorldPublicType query) = query

publicQuestionIsType :: WorldPublicQuestion -> Bool
publicQuestionIsType WorldPublicInfo{} = False
publicQuestionIsType WorldPublicType{} = True

-- Operands only: source, imports, effect row and native type witnesses belong
-- to the held World's protected observation scaffold.
data WorldObservationQuery
  = WorldObservationInfo StructuredInspection
  | WorldObservationType StructuredInspection
  | WorldObservationRowFit StructuredInspection String
  | WorldObservationExpression InspectionProvenance String
  | WorldObservationTypeSearch InspectionProvenance String Int
  deriving (Eq, Show)

-- Recipe bytes and reservations are request data. Runtime admission and the
-- held-world owner, rather than a digest or a slot constructor, grant use.
data WorldCellRecipe = WorldCellRecipe
  { worldCellSource :: String
  , worldCellTemplate :: String
  }
  | ResidentWorldCell
  { worldCellSource :: String
  , residentPreamble :: String
  , residentEffectRow :: String
  } deriving (Eq, Show)

-- Correlated input data; only the owning row receiver can admit its contents.
data WorldCellOperandRequest = WorldCellOperandRequest FilePath BS.ByteString BS.ByteString
  deriving (Eq, Show)

-- Only source syntax crosses the planning boundary. The declaration module
-- is distinct from authored import lines and has no interface authority.
data WorldCellSyntax = WorldCellSyntax [String] (Maybe String)
  deriving (Eq, Show)

data WorldCellPlanRequest = WorldCellPlanRequest
  { worldCellPlanIdentity :: BS.ByteString
  , worldCellPlanSyntax :: WorldCellSyntax
  , worldCellPlanRecipe :: WorldCellRecipe
  , worldCellPlanOperand :: Maybe BS.ByteString
  , worldCellPlanOutput :: FilePath
  } deriving (Eq, Show)

data PlannedCellSlot = PlannedPrologue Word64 | PlannedDeclaration Word64
  | PlannedBind Word64 | PlannedExpression
  deriving (Eq, Show)

data WorldCellPrepareRequest = WorldCellPrepareRequest
  { worldCellPrepareIdentity :: String
  , worldCellPrepareRealization :: String
  , worldCellPrepareRecipe :: WorldCellRecipe
  , worldCellPrepareOperand :: Maybe WorldCellOperandRequest
  , worldCellPreparePlan :: BS.ByteString
  , worldCellPrepareAdmission :: BS.ByteString
  , worldCellPrepareDefiningScope :: Word64
  , worldCellPrepareSlots :: [(Word64,PlannedCellSlot)]
  , worldCellPrepareDirectory :: FilePath
  , worldCellPrepareOutput :: FilePath
  , worldCellPrepareRowOffer :: [(BS.ByteString,Word64)]
  , worldCellPrepareFileOffer :: [(BS.ByteString,Word64)]
  } deriving (Eq, Show)

validWorldCellRecipe :: WorldCellRecipe -> Bool
validWorldCellRecipe recipe = utf8Within limit (worldCellSource recipe) && case recipe of
  WorldCellRecipe _ template -> utf8Within limit template
  ResidentWorldCell _ header row -> not (null row) && utf8Within limit (header ++ row)
  where limit = 2 * 1024 * 1024

validWorldCellPath :: FilePath -> Bool
validWorldCellPath path = validReference path && utf8Within 65536 path

utf8Within :: Integer -> String -> Bool
utf8Within limit = (<= limit) . toInteger . LBS.length
  . LBS.take (fromInteger (limit + 1)) . LTE.encodeUtf8 . LT.pack

validWorldCellPlanRequest :: WorldCellPlanRequest -> Bool
validWorldCellPlanRequest request = BS.length (worldCellPlanIdentity request) == 32
  && all validLine imports && maybe True validLine declaration
  && validWorldCellRecipe (worldCellPlanRecipe request)
  && maybe True ((== 32) . BS.length) (worldCellPlanOperand request)
  && validWorldCellPath (worldCellPlanOutput request)
  where
    WorldCellSyntax imports declaration = worldCellPlanSyntax request
    validLine line = validReference line && '\n' `notElem` line

validWorldCellOperand :: WorldCellOperandRequest -> Bool
validWorldCellOperand (WorldCellOperandRequest path sha semantic) = validWorldCellPath path && BS.length sha == 32 && BS.length semantic == 32

data PlannedCellModuleKind = PlannedLibrary | PlannedValue deriving (Eq,Ord)

validWorldCellPrepareRequest :: WorldCellPrepareRequest -> Bool
validWorldCellPrepareRequest request = validWorldIdentity (worldCellPrepareIdentity request)
  && validWorldRealizationReference (worldCellPrepareRealization request)
  && validWorldCellRecipe (worldCellPrepareRecipe request)
  && not (BS.null (worldCellPreparePlan request)) && BS.length (worldCellPreparePlan request) <= 8 * 1024 * 1024
  && BS.length (worldCellPrepareAdmission request) == 32
  && maybe True validWorldCellOperand (worldCellPrepareOperand request)
  && length slots <= 10000
  && map fst slots == take (length slots) [0..]
  && all validSlot (map snd slots)
  && Set.size (Set.fromList owners) == length owners
  && all validWorldCellPath [worldCellPrepareDirectory request,worldCellPrepareOutput request]
  && validOffer (worldCellPrepareRowOffer request)
  && validOffer (worldCellPrepareFileOffer request)
  where
    validOffer entries = all (\(digest,bytes) -> BS.length digest == 32 && bytes > 0 && bytes <= 64 * 1024 * 1024) entries
      && and (zipWith (\a b -> fst a < fst b) entries (drop 1 entries))
    slots = worldCellPrepareSlots request
    owners = concatMap (owner . snd) slots
    owner slot = case slot of
      PlannedPrologue value -> [(PlannedLibrary,value)]
      PlannedDeclaration value -> [(PlannedLibrary,value)]
      PlannedBind value -> [(PlannedValue,value)]
      PlannedExpression -> []
    validSlot = all ((> 0) . snd) . owner

validWorldQueryRequest :: WorldQueryRequest -> Bool
validWorldQueryRequest request = validWorldIdentity (worldQueryIdentity request)
  && validWorldRealizationReference (worldQueryRealization request) && validReference (worldQueryOutput request)
  && case worldQueryQuestion request of
    WorldPublicModuleQuery question -> case structuredScope (publicQuestionInspection question) of
      StructuredPublicModule name -> validReference name
      StructuredCurrentScope -> False
    WorldScopedQuery query -> case query of
      WorldObservationInfo question -> current question
      WorldObservationType question -> current question
      WorldObservationRowFit question owner -> current question && structuredNamespace question /= StructuredAnyName && validReference owner
      WorldObservationExpression _ expression -> validReference expression
      WorldObservationTypeSearch _ expression limit -> validReference expression && limit > 0
  where current question = structuredScope question == StructuredCurrentScope && validReference (structuredName question)

data EnsureExactInputsOutcome
  = ExactInputsReady String String WorldResidency
  | ExactInputsNeedsAcquisition String WorldAcquisitionMiss
  | ExactInputsRejected ExactInputsRejection
  deriving (Eq, Show)

-- Known lookup facts about the requested issued realization, not eviction events.
data WorldAcquisitionMiss = WorldNotResidentOnThisWorker | WorldDifferentWorker
  deriving (Eq,Show)

-- Storage observations from the actual admission; neither constructor pins a worker.
data WorldResidency = WorldRetainedAtAdmission | WorldActiveOnly WorldNonRetentionReason
  deriving (Eq, Show)
data WorldNonRetentionReason = WorldStorageAllowanceExceeded Integer Integer
  deriving (Eq, Show)

data ExactInputsRejection
  = UnsupportedOperation | InvalidRealization | InvalidRoot | AcquisitionRejected
  deriving (Eq, Show)

-- Bound UTF-8 expansion before materializing the reference. The envelope and
-- frame length are charged to the existing aggregate response payload budget.
encodeEnsureExactInputsOutcomeWithin :: Integer -> EnsureExactInputsOutcome -> Maybe BS.ByteString
encodeEnsureExactInputsOutcomeWithin budget outcome = case outcome of
  ExactInputsReady root reference residency | validWorldIdentity root && validWorldRealizationReference reference -> do
    storage <- residencyFrame residency
    encodedRoot <- referenceFrame (budget - 13) root
    encodedReference <- referenceFrame (budget - 9 - toInteger (BS.length encodedRoot) - toInteger (BS.length storage)) reference
    pure ("TPEXO004" <> BS.singleton 0 <> encodedRoot <> encodedReference <> storage)
  ExactInputsReady _ _ _ -> Nothing
  ExactInputsNeedsAcquisition root reason | validWorldIdentity root -> do
    encoded <- referenceFrame (budget - 10) root
    pure ("TPEXO004" <> BS.singleton 1 <> encoded <> BS.singleton (case reason of
      WorldNotResidentOnThisWorker -> 0
      WorldDifferentWorker -> 1))
  ExactInputsNeedsAcquisition _ _ -> Nothing
  ExactInputsRejected cause
    | budget < 10 -> Nothing
    | otherwise -> Just ("TPEXO004" <> BS.pack [2, rejectionTag cause])
  where
    residencyFrame WorldRetainedAtAdmission = Just (BS.singleton 0)
    residencyFrame (WorldActiveOnly (WorldStorageAllowanceExceeded required limit))
      | required > limit && all (\n -> n >= 0 && n <= toInteger (maxBound :: Word64)) [required,limit] =
          Just (BS.singleton 1 <> putU64 (fromInteger required) <> putU64 (fromInteger limit))
      | otherwise = Nothing
    referenceFrame remaining reference
      | remaining < 4 = Nothing
      | otherwise =
          let limit = min (remaining - 4) (toInteger (maxBound :: Word32))
              prefix = LBS.take (fromInteger (limit + 1)) (LTE.encodeUtf8 (LT.pack reference))
          in if toInteger (LBS.length prefix) > limit then Nothing else
            let bytes = LBS.toStrict prefix
            in if BS.null bytes || BS.elem 0 bytes then Nothing else
              Just (putU32 (BS.length bytes) <> bytes)
    rejectionTag UnsupportedOperation = 0
    rejectionTag InvalidRealization = 1
    rejectionTag InvalidRoot = 2
    rejectionTag AcquisitionRejected = 3

data RequestField
  = Input FilePath
  | OutputDir FilePath
  | Target String
  | Targets [String]
  | Include FilePath
  | BindGen Word64
  | SessionRoot FilePath
  | SessionIncarnation String
  | InjectVal String
  | Turn
  | TurnTemplate String FilePath
  | TurnOut FilePath
  | TurnVerdict String
  | Classify
  | ClassifyOut FilePath
  | CellPlan
  | CheckSource
  | CellTemplate FilePath
  | CellOut FilePath
  | HarnessProfile
  | BuildProductsDir FilePath
  | ModuleCandidates FilePath
  | CertifyHomeProducts
  | SessionArtifacts FilePath
  | DeclarationJoin FilePath
  | DeclarationJoinOut FilePath
  | InspectType String
  | InspectInfo String
  | InspectBrowse String
  | InspectBrowseExpanded String
  | InspectScopeBrowse
  | InspectBrowseBounded String Bool Int
  | InspectSearch String
  | InspectSearchBounded String Int
  | InspectStructuredInfo StructuredInspection
  | InspectStructuredType StructuredInspection
  | InspectOut FilePath
  | InspectTypeBatch FilePath
  | RetainedGeneration SymbolIdentity Word64
  | ActivationPreview
  | InspectionStrict
  | PortableOutput
  | EnsureExactInputs ExactInputsRequest
  | WorldQuery WorldQueryRequest
  | WorldCellPlan WorldCellPlanRequest
  | WorldCellPrepare WorldCellPrepareRequest
  deriving (Eq, Show)

-- | A direct invocation inherits its process directory. Resident requests
-- supply an absolute directory shared by transport paths and GHC defaults.
data RequestDirectory = ProcessDirectory | FramedDirectory !FilePath
  deriving (Eq, Show)

requestWorkingDirectory :: RequestDirectory -> Maybe FilePath
requestWorkingDirectory ProcessDirectory = Nothing
requestWorkingDirectory (FramedDirectory cwd) = Just cwd

-- A search root may denote the current directory, even when empty.
resolveRequestPath :: RequestDirectory -> FilePath -> FilePath
resolveRequestPath ProcessDirectory path = path
resolveRequestPath (FramedDirectory cwd) "." = cwd
resolveRequestPath (FramedDirectory cwd) path = cwd </> path

-- | Decoded worker transport fields. Only pure full admission may turn this
-- record into compiler inputs; compiler helpers consume the admitted payload.
data WorkerRequest = WorkerRequest
  { requestDirectory :: !RequestDirectory
  , requestWorkload :: CompileWorkload
  , requestCompilerJobs :: Int
  , requestCompilerCapabilities :: Int
  , requestOutDir :: Maybe FilePath
  , requestTarget :: Maybe String
  , requestTargets :: [String]
  , requestIncludes :: [FilePath]
  , requestFiles :: [FilePath]
  , requestBindGen :: Maybe Word64
  , requestSessionRoot :: Maybe FilePath
  -- | This session's incarnation identity (decimal text, the Rust
  -- @SessionId@), when the caller has one. Lets the resident worker's
  -- 'Tidepool.GhcPipeline.GutsMemo' retain a @Tidepool.Session.*@ entry
  -- across transactions within one incarnation instead of evicting it
  -- unconditionally at every transaction boundary; absent for a one-shot
  -- compile or an older caller, which keeps today's full eviction.
  , requestSessionIncarnation :: Maybe String
  , requestInjectVals :: [String]
  , requestTurn :: Bool
  , requestTurnTemplates :: [(String, FilePath)]
  , requestTurnOut :: Maybe FilePath
  , requestTurnVerdict :: Maybe String
  , requestClassify :: Bool
  , requestClassifyOut :: Maybe FilePath
  , requestCheckSource :: Bool
  , requestCellPlan :: Bool
  , requestCellTemplate :: Maybe FilePath
  , requestCellOut :: Maybe FilePath
  , requestHarnessProfile :: Bool
  , requestBuildProductsDir :: Maybe FilePath
  , requestModuleCandidates :: Maybe FilePath
  , requestCertifyHomeProducts :: Bool
  , requestSessionArtifacts :: Maybe FilePath
  , requestDeclarationJoin :: Maybe FilePath
  , requestDeclarationJoinOut :: Maybe FilePath
  , requestInspections :: [InspectionRequest]
  , requestInspectOut :: Maybe FilePath
  , requestInspectTypeBatch :: Maybe FilePath
  -- | Executable imports: symbols the caller has already retained at a prior
  -- generation. The projection excludes each one from recovery and declares
  -- it as a global carrying that generation, even when its defining module
  -- is compiled alongside this request as a home module.
  , requestRetainedGenerations :: Map SymbolIdentity Word64
  -- | A turn that also writes its target's prepared-STG program from the
  -- same compile, linked against 'requestRetainedGenerations'.
  , requestActivationPreview :: Bool
  , requestPortableOutput :: Bool
  , requestEnsureExactInputs :: Maybe ExactInputsRequest
  , requestWorldQuery :: Maybe WorldQueryRequest
  , requestWorldCellPlan :: Maybe WorldCellPlanRequest
  , requestWorldCellPrepare :: Maybe WorldCellPrepareRequest
  , requestInspectionStrict :: Bool
  }
  deriving (Eq, Show)

-- Decoded fields never enter compiler helpers. Admission owns their complete
-- relationship and retains only shared compiler policy plus one closed payload.
data RequestOptions = RequestOptions
  { optionDirectory :: !RequestDirectory
  , optionWorkload :: CompileWorkload
  , optionCompilerJobs :: Int
  , optionCompilerCapabilities :: Int
  , optionIncludes :: [FilePath]
  , optionBindGen :: Maybe Word64
  , optionSessionRoot :: Maybe FilePath
  , optionSessionIncarnation :: Maybe String
  , optionInjectVals :: [String]
  , optionHarnessProfile :: Bool
  , optionBuildProductsDir :: Maybe FilePath
  , optionModuleCandidates :: Maybe FilePath
  , optionSessionArtifacts :: Maybe FilePath
  , optionRetainedGenerations :: Map SymbolIdentity Word64
  } deriving (Eq, Show)

data SourceRequest = SourceRequest
  { payloadSourceInput :: FilePath, payloadSourceAdditionalInputs :: [FilePath] } deriving (Eq, Show)
data SourceOutputKind = ProduceNativeOriginals | CertifyHomeOriginals | ProducePortableExecutable
  deriving (Eq, Show)
data SourceOutput
  = NativeSourceOutput (Maybe FilePath) (NonEmpty String)
  | CertifiedSourceOutput (Maybe FilePath) (NonEmpty String)
  | PortableSourceOutput FilePath (NonEmpty String)
  deriving (Eq, Show)
data SourceProductRequest = SourceProductRequest
  { payloadSourceProductSource :: SourceRequest, payloadSourceProductOutput :: SourceOutput } deriving (Eq, Show)
data TurnRequest = TurnRequest
  { payloadTurnSourceRequest :: SourceRequest, payloadTurnOutput :: FilePath, payloadTurnVerdict :: Maybe String
  , payloadTurnTemplates :: [(String,FilePath)], payloadTurnOutputDirectory :: Maybe FilePath } deriving (Eq, Show)
data ClassificationRequest = ClassificationRequest
  { payloadClassificationSources :: [FilePath], payloadClassificationOutput :: FilePath, payloadClassificationOutputDirectory :: Maybe FilePath } deriving (Eq, Show)
data InspectionPayload = InspectionPayload
  { payloadInspectionInputs :: [(FilePath, InspectionRequest)]
  , payloadInspectionOutput :: FilePath, payloadInspectionBatch :: Maybe FilePath, payloadInspectionStrict :: Bool, payloadInspectionOutputDirectory :: Maybe FilePath
  } deriving (Eq, Show)
data CellRequest = CellRequest
  { payloadCellSourceRequest :: SourceRequest, payloadCellTemplate :: FilePath, payloadCellOutput :: FilePath
  , payloadCellTemplates :: [(String,FilePath)], payloadCellOutputDirectory :: Maybe FilePath } deriving (Eq, Show)
data AdmittedRequestOperation
  = AdmittedEnsureExactInputsPayload ExactInputsRequest
  | AdmittedWorldQueryPayload WorldQueryRequest
  | AdmittedWorldCellPlanPayload WorldCellPlanRequest
  | AdmittedWorldCellPreparePayload WorldCellPrepareRequest
  | AdmittedSourcePayload SourceProductRequest
  | AdmittedTurnPayload TurnRequest
  | AdmittedActivationPreviewPayload TurnRequest
  | AdmittedClassificationPayload ClassificationRequest
  | AdmittedInspectionPayload InspectionPayload
  | AdmittedCellPlanPayload CellRequest
  | AdmittedSourceCheckPayload SourceRequest
  | AdmittedDeclarationPayload FilePath FilePath
  deriving (Eq, Show)
data AdmittedWorkerRequest = AdmittedWorkerRequest RequestOptions AdmittedRequestOperation
  deriving (Eq, Show)

admittedRequestOptions :: AdmittedWorkerRequest -> RequestOptions
admittedRequestOptions (AdmittedWorkerRequest options _) = options
admittedRequestOperation :: AdmittedWorkerRequest -> AdmittedRequestOperation
admittedRequestOperation (AdmittedWorkerRequest _ operation) = operation

-- Reporting only. Production dispatch consumes the payload-bearing variant.
requestOperation :: AdmittedWorkerRequest -> RequestOperation
requestOperation = admittedOperationTag . admittedRequestOperation

admittedOperationTag :: AdmittedRequestOperation -> RequestOperation
admittedOperationTag operation = case operation of
  AdmittedEnsureExactInputsPayload value -> EnsureExactInputsOperation value
  AdmittedWorldQueryPayload value -> WorldQueryOperation value
  AdmittedWorldCellPlanPayload value -> WorldCellPlanOperation value
  AdmittedWorldCellPreparePayload value -> WorldCellPrepareOperation value
  AdmittedSourcePayload _ -> SourceOperation
  AdmittedTurnPayload _ -> TurnOperation
  AdmittedActivationPreviewPayload _ -> ActivationPreviewOperation
  AdmittedClassificationPayload _ -> ClassificationOperation
  AdmittedInspectionPayload _ -> InspectionOperation
  AdmittedCellPlanPayload _ -> CellPlanOperation
  AdmittedSourceCheckPayload _ -> SourceCheckOperation
  AdmittedDeclarationPayload manifest output -> DeclarationOperation manifest output

data RequestSourceRole = PrimarySource | AdditionalSource | InspectionSource Int | InspectionBatchSource
  deriving (Eq, Show)

admittedSourceFiles :: AdmittedWorkerRequest -> [FilePath]
admittedSourceFiles request = case admittedRequestOperation request of
  AdmittedSourcePayload request -> sources (payloadSourceProductSource request)
  AdmittedSourceCheckPayload source -> sources source
  AdmittedTurnPayload turn -> sources (payloadTurnSourceRequest turn)
  AdmittedActivationPreviewPayload turn -> sources (payloadTurnSourceRequest turn)
  AdmittedCellPlanPayload cell -> sources (payloadCellSourceRequest cell)
  AdmittedClassificationPayload classification -> payloadClassificationSources classification
  AdmittedInspectionPayload inspection -> map fst (payloadInspectionInputs inspection) ++ maybe [] (:[]) (payloadInspectionBatch inspection)
  _ -> []
  where sources source = payloadSourceInput source : payloadSourceAdditionalInputs source

-- Path replacement preserves the admitted operation's shape, nonempty paths
-- and query pairing.
traverseAdmittedSources :: MonadFail f => (RequestSourceRole -> FilePath -> f FilePath)
  -> AdmittedWorkerRequest -> f AdmittedWorkerRequest
traverseAdmittedSources replacePath (AdmittedWorkerRequest options operation) = AdmittedWorkerRequest options <$> case operation of
  AdmittedSourcePayload request -> (\source -> AdmittedSourcePayload (request {payloadSourceProductSource=source})) <$> sourcePaths (payloadSourceProductSource request)
  AdmittedSourceCheckPayload source -> AdmittedSourceCheckPayload <$> sourcePaths source
  AdmittedTurnPayload turn -> AdmittedTurnPayload <$> turnPaths turn
  AdmittedActivationPreviewPayload turn -> AdmittedActivationPreviewPayload <$> turnPaths turn
  AdmittedCellPlanPayload cell -> AdmittedCellPlanPayload <$> cellPaths cell
  AdmittedClassificationPayload classification -> (\paths -> AdmittedClassificationPayload (classification {payloadClassificationSources=paths}))
    <$> traverse (\(index,path) -> replace (if index == (0 :: Int) then PrimarySource else AdditionalSource) path) (zip [0..] (payloadClassificationSources classification))
  AdmittedInspectionPayload inspection -> (\inputs batch -> AdmittedInspectionPayload (inspection {payloadInspectionInputs=inputs,payloadInspectionBatch=batch}))
    <$> traverse (\(index,(path,query)) -> (\copy -> (copy,query)) <$> replace (InspectionSource index) path)
      (zip [0..] (payloadInspectionInputs inspection))
    <*> traverse (replace InspectionBatchSource) (payloadInspectionBatch inspection)
  other -> pure other
  where
    replace role original = do
      copied <- replacePath role original
      if null copied then fail "source rewriting erased an admitted input path" else pure copied
    sourcePaths source = SourceRequest <$> replace PrimarySource (payloadSourceInput source)
      <*> traverse (replace AdditionalSource) (payloadSourceAdditionalInputs source)
    turnPaths turn = (\source -> turn {payloadTurnSourceRequest=source}) <$> sourcePaths (payloadTurnSourceRequest turn)
    cellPaths cell = (\source -> cell {payloadCellSourceRequest=source}) <$> sourcePaths (payloadCellSourceRequest cell)

admitWorkerRequest :: WorkerRequest -> Either RequestShapeError AdmittedWorkerRequest
admitWorkerRequest args = do
  if requestCompilerJobs args > 0 && requestCompilerCapabilities args > 0
    then pure () else Left InvalidCompilerBudget
  tag <- admitOperationTag args
  checkExclusivePayload tag
  _ <- traverse (required RequiredOutputDirectory . Just) (requestOutDir args)
  _ <- traverse (\(kind,path) -> (,) <$> required RequiredTemplateKind (Just kind) <*> required RequiredTemplatePath (Just path)) (requestTurnTemplates args)
  operation <- case tag of
    EnsureExactInputsOperation value -> pure (AdmittedEnsureExactInputsPayload value)
    WorldQueryOperation value -> pure (AdmittedWorldQueryPayload value)
    WorldCellPlanOperation value -> pure (AdmittedWorldCellPlanPayload value)
    WorldCellPrepareOperation value -> pure (AdmittedWorldCellPreparePayload value)
    SourceOperation -> do
      selectedSource <- source
      requested <- case requestTargets args of [] -> pure (maybe [] (:[]) (requestTarget args)); values -> pure values
      targets <- case requested of
        [] -> Left MissingRequestTargets
        first:rest -> (:|) <$> required RequiredTarget (Just first) <*> traverse (required RequiredTarget . Just) rest
      output <- if requestPortableOutput args
        then PortableSourceOutput <$> required RequiredPortableOutputDirectory (requestOutDir args) <*> pure targets
        else pure ((if requestCertifyHomeProducts args then CertifiedSourceOutput else NativeSourceOutput) (requestOutDir args) targets)
      pure (AdmittedSourcePayload (SourceProductRequest selectedSource output))
    TurnOperation -> AdmittedTurnPayload <$> turn
    ActivationPreviewOperation -> do
      unlessShape (length (requestFiles args) == 1 && null (requestTurnTemplates args)
        && requestTurnVerdict args == Nothing && not (requestHarnessProfile args)
        && null (requestInjectVals args) && Map.null (requestRetainedGenerations args)) InvalidActivationPreviewShape
      AdmittedActivationPreviewPayload <$> turn
    ClassificationOperation -> AdmittedClassificationPayload <$> (ClassificationRequest
      <$> (nonempty (requestFiles args) >>= traverse (required RequiredClassificationSource . Just)) <*> required RequiredClassificationOutput (requestClassifyOut args) <*> pure (requestOutDir args))
    InspectionOperation -> do
      let paths = requestFiles args; queries = requestInspections args
      unlessShape (not (null paths) && length paths == length queries) InvalidInspectionShape
      unlessShape (case requestInspectTypeBatch args of
        Nothing -> True
        Just _ -> length queries > 1 && all isTypeQuery queries) InvalidInspectionShape
      _ <- traverse (required RequiredInspectionSource . Just) paths
      _ <- traverse (required RequiredInspectionBatch . Just) (requestInspectTypeBatch args)
      output <- required RequiredInspectionOutput (requestInspectOut args)
      pure (AdmittedInspectionPayload (InspectionPayload (zip paths queries) output
        (requestInspectTypeBatch args) (requestInspectionStrict args) (requestOutDir args)))
    CellPlanOperation -> AdmittedCellPlanPayload <$> cell
    SourceCheckOperation -> AdmittedSourceCheckPayload <$> source
    DeclarationOperation manifest output -> AdmittedDeclarationPayload
      <$> required RequiredDeclarationManifest (Just manifest) <*> required RequiredDeclarationOutput (Just output)
  pure (AdmittedWorkerRequest options operation)
  where
    options = RequestOptions
      { optionDirectory = requestDirectory args
      , optionWorkload = requestWorkload args
      , optionCompilerJobs = requestCompilerJobs args
      , optionCompilerCapabilities = requestCompilerCapabilities args
      , optionIncludes = requestIncludes args
      , optionBindGen = requestBindGen args
      , optionSessionRoot = requestSessionRoot args
      , optionSessionIncarnation = requestSessionIncarnation args
      , optionInjectVals = requestInjectVals args
      , optionHarnessProfile = requestHarnessProfile args
      , optionBuildProductsDir = requestBuildProductsDir args
      , optionModuleCandidates = requestModuleCandidates args
      , optionSessionArtifacts = requestSessionArtifacts args
      , optionRetainedGenerations = requestRetainedGenerations args
      }
    required label = maybe (Left (MissingRequestField label)) (\value -> if null value then Left (MissingRequestField label) else Right value)
    nonempty [] = Left MissingRequestSource
    nonempty values = pure values
    source = case requestFiles args of
      [] -> Left MissingRequestSource
      path:rest -> SourceRequest <$> required RequiredSourcePath (Just path) <*> traverse (required RequiredSourcePath . Just) rest
    turn = TurnRequest <$> source <*> required RequiredTurnOutput (requestTurnOut args) <*> pure (requestTurnVerdict args)
      <*> pure (requestTurnTemplates args) <*> pure (requestOutDir args)
    cell = CellRequest <$> source <*> required RequiredCellTemplate (requestCellTemplate args) <*> required RequiredCellOutput (requestCellOut args)
      <*> pure (requestTurnTemplates args) <*> pure (requestOutDir args)
    unlessShape True _ = Right ()
    unlessShape False failure = Left failure
    isTypeQuery (InspectTypeOf _) = True
    isTypeQuery _ = False
    checkExclusivePayload tag = do
      let turnMode = tag `elem` [TurnOperation, ActivationPreviewOperation]
          cellMode = tag == CellPlanOperation
          inspectionMode = tag == InspectionOperation
          classificationMode = tag == ClassificationOperation
      unlessShape (turnMode || requestTurnOut args == Nothing && requestTurnVerdict args == Nothing) ConflictingRequestFields
      unlessShape (cellMode || requestCellTemplate args == Nothing && requestCellOut args == Nothing) ConflictingRequestFields
      unlessShape (turnMode || cellMode || null (requestTurnTemplates args)) ConflictingRequestFields
      unlessShape (tag == SourceOperation || requestTarget args == Nothing && null (requestTargets args)) ConflictingRequestFields
      unlessShape (classificationMode || requestClassifyOut args == Nothing) ConflictingRequestFields
      unlessShape (inspectionMode || requestInspectOut args == Nothing && requestInspectTypeBatch args == Nothing && not (requestInspectionStrict args)) ConflictingRequestFields

-- | Authority-free operation labels for reporting and pure shape comparison.
-- Production consumers use AdmittedRequestOperation and its required payload.
data RequestOperation
  = EnsureExactInputsOperation ExactInputsRequest
  | WorldQueryOperation WorldQueryRequest
  | WorldCellPlanOperation WorldCellPlanRequest
  | WorldCellPrepareOperation WorldCellPrepareRequest
  | SourceOperation
  | TurnOperation
  | ActivationPreviewOperation
  | ClassificationOperation
  | InspectionOperation
  | CellPlanOperation
  | SourceCheckOperation
  | DeclarationOperation FilePath FilePath
  deriving (Eq, Show)

-- Names are data, so refusal consumers never branch on rendered labels.
data RequiredRequestField
  = RequiredSourcePath | RequiredTarget | RequiredOutputDirectory | RequiredPortableOutputDirectory | RequiredTurnOutput | RequiredCellTemplate | RequiredCellOutput | RequiredClassificationSource | RequiredClassificationOutput | RequiredInspectionSource | RequiredInspectionBatch | RequiredInspectionOutput | RequiredDeclarationManifest | RequiredDeclarationOutput | RequiredTemplateKind | RequiredTemplatePath
  deriving (Eq, Show)

data RequestShapeError
  = InvalidExactInputsShape
  | InvalidWorldQueryShape
  | InvalidWorldCellShape
  | InvalidSourceCheckShape
  | InvalidPortableOutputShape
  | InvalidCellPlanShape
  | IncompleteDeclarationOperation
  | ConflictingRequestOperations
  | PreviewRequiresTurn
  | InvalidCompilerBudget
  | MissingRequestSource
  | MissingRequestTargets
  | MissingRequestField RequiredRequestField
  | InvalidInspectionShape
  | InvalidActivationPreviewShape
  | ConflictingRequestFields
  deriving (Eq, Show)

-- Keep mode shape policy pure. Manifest contents and exact-scope authority are
-- admitted by Main at the point where their I/O is performed.
validateRequestShape :: WorkerRequest -> Either RequestShapeError ()
validateRequestShape args = () <$ admitWorkerRequest args

admitOperationTag :: WorkerRequest -> Either RequestShapeError RequestOperation
admitOperationTag args
  | Just request <- requestEnsureExactInputs args =
      if validExactInputsRequest request && args == envelope { requestEnsureExactInputs = Just request }
      then Right (EnsureExactInputsOperation request)
      else Left InvalidExactInputsShape
  | Just request <- requestWorldQuery args =
      if validWorldQueryRequest request && args == envelope { requestWorldQuery = Just request }
      then Right (WorldQueryOperation request)
      else Left InvalidWorldQueryShape
  | Just request <- requestWorldCellPlan args =
      if validWorldCellPlanRequest request && args == envelope { requestWorldCellPlan = Just request }
      then Right (WorldCellPlanOperation request)
      else Left InvalidWorldCellShape
  | Just request <- requestWorldCellPrepare args =
      if validWorldCellPrepareRequest request && args == envelope { requestWorldCellPrepare = Just request }
      then Right (WorldCellPrepareOperation request)
      else Left InvalidWorldCellShape
  | requestCheckSource args && not validSourceCheck = Left InvalidSourceCheckShape
  | requestCellPlan args && not validCellPlan = Left InvalidCellPlanShape
  | requestActivationPreview args && not (requestTurn args) = Left PreviewRequiresTurn
  | requestPortableOutput args && not validPortableOutput = Left InvalidPortableOutputShape
  | otherwise = do
      declaration <- case (requestDeclarationJoin args, requestDeclarationJoinOut args) of
        (Nothing, Nothing) -> Right []
        (Just manifest, Just output) -> Right [DeclarationOperation manifest output]
        _ -> Left IncompleteDeclarationOperation
      if requestCertifyHomeProducts args && not (null (declaration ++ operations))
        then Left ConflictingRequestOperations
        else pure ()
      case declaration ++ operations of
        [] -> Right SourceOperation
        [operation] -> Right operation
        _ -> Left ConflictingRequestOperations
  where
    envelope = (emptyWorkerRequest (requestDirectory args))
      { requestWorkload = requestWorkload args
      , requestCompilerJobs = requestCompilerJobs args
      , requestCompilerCapabilities = requestCompilerCapabilities args }
    operations = [operation | (selected, operation) <-
      [ (requestTurn args, if requestActivationPreview args then ActivationPreviewOperation else TurnOperation)
      , (requestClassify args, ClassificationOperation)
      , (not (null (requestInspections args)), InspectionOperation)
      , (requestCellPlan args, CellPlanOperation)
      , (requestCheckSource args, SourceCheckOperation)
      ] , selected]
    validPortableOutput = length (requestFiles args) == 1
      && present (requestOutDir args)
      && (maybe False (not . null) (requestTarget args) || not (null (requestTargets args)))
      && maybe True (not . null) (requestTarget args) && all (not . null) (requestTargets args)
      && null operations && not hasSessionScope
      && not (present (requestSessionIncarnation args)) && not (present (requestBindGen args))
      && not (present (requestModuleCandidates args)) && not (requestCertifyHomeProducts args)
      && not (present (requestDeclarationJoin args)) && not (present (requestDeclarationJoinOut args))
      && Map.null (requestRetainedGenerations args)
    validSourceCheck = length (requestFiles args) == 1
      && not (requestCellPlan args) && not (requestTurn args) && not (requestClassify args)
      && null (requestInspections args) && not hasSessionScope
      && not (present (requestDeclarationJoin args)) && not (present (requestDeclarationJoinOut args))
      && not (requestCertifyHomeProducts args) && not (requestActivationPreview args)
      && not (requestHarnessProfile args)
      && not (present (requestOutDir args)) && not (present (requestTarget args))
      && null (requestTargets args) && not (present (requestBindGen args))
      && null (requestTurnTemplates args) && not (present (requestTurnOut args))
      && not (present (requestTurnVerdict args))
      && not (present (requestCellOut args)) && not (present (requestCellTemplate args))
      && not (present (requestClassifyOut args)) && not (present (requestInspectOut args))
      && not (present (requestInspectTypeBatch args)) && not (present (requestSessionArtifacts args))
      && not (present (requestSessionIncarnation args))
      && not (requestInspectionStrict args)
      && Map.null (requestRetainedGenerations args)
    validCellPlan = length (requestFiles args) == 1
      && not (requestTurn args) && not (requestClassify args)
      && null (requestInspections args) && not (present (requestSessionArtifacts args))
      && not (present (requestDeclarationJoin args)) && not (present (requestModuleCandidates args))
      && not (requestCertifyHomeProducts args) && not (requestActivationPreview args)
      && not (present (requestBindGen args))
      && Map.null (requestRetainedGenerations args)
    hasSessionScope = not (null (requestInjectVals args))
      || present (requestSessionRoot args) || present (requestSessionArtifacts args)
    present = maybe False (const True)

emptyWorkerRequest :: RequestDirectory -> WorkerRequest
emptyWorkerRequest directory = WorkerRequest
  { requestDirectory = directory
  , requestWorkload = Foreground
  , requestCompilerJobs = 1
  , requestCompilerCapabilities = 1
  , requestOutDir = Nothing
  , requestTarget = Nothing
  , requestTargets = []
  , requestIncludes = []
  , requestFiles = []
  , requestBindGen = Nothing
  , requestSessionRoot = Nothing
  , requestSessionIncarnation = Nothing
  , requestInjectVals = []
  , requestTurn = False
  , requestTurnTemplates = []
  , requestTurnOut = Nothing
  , requestTurnVerdict = Nothing
  , requestClassify = False
  , requestClassifyOut = Nothing
  , requestCheckSource = False
  , requestCellPlan = False
  , requestCellTemplate = Nothing
  , requestCellOut = Nothing
  , requestHarnessProfile = False
  , requestBuildProductsDir = Nothing
  , requestModuleCandidates = Nothing
  , requestCertifyHomeProducts = False
  , requestSessionArtifacts = Nothing
  , requestDeclarationJoin = Nothing
  , requestDeclarationJoinOut = Nothing
  , requestInspections = []
  , requestInspectOut = Nothing
  , requestInspectTypeBatch = Nothing
  , requestRetainedGenerations = Map.empty
  , requestActivationPreview = False
  , requestPortableOutput = False
  , requestEnsureExactInputs = Nothing
  , requestWorldQuery = Nothing
  , requestWorldCellPlan = Nothing
  , requestWorldCellPrepare = Nothing
  , requestInspectionStrict = False
  }

data InspectionRequest
  = InspectTypeOf String
  | InspectNameInfo String
  | InspectModule String Bool
  | InspectModuleBounded String Bool Int
  | InspectScope
  | InspectTypeSearch String
  | InspectTypeSearchBounded String Int
  | InspectStructuredInfoOf StructuredInspection
  | InspectStructuredTypeOf StructuredInspection
  | InspectKeyedAvailability StructuredInspection String
  deriving (Eq, Show)

data StructuredNameScope
  = StructuredCurrentScope
  | StructuredPublicModule String
  deriving (Eq, Show)

data StructuredNameNamespace
  = StructuredAnyName
  | StructuredValueName
  | StructuredTypeName
  | StructuredConstructorName
  | StructuredFieldName
  deriving (Eq, Show)

data ExactNameInspection = ExactNameInspection
  { exactNameScope :: StructuredNameScope, exactNameNamespace :: StructuredNameNamespace, exactNameQuery :: String
  } deriving (Eq, Show)

data InspectionProvenance = InspectionProvenance
  { inspectionGeneration :: Word64,
    inspectionFingerprint :: String
  }
  deriving (Eq, Show)

data StructuredInspection = StructuredInspection
  { structuredScope :: StructuredNameScope,
    structuredNamespace :: StructuredNameNamespace,
    structuredName :: String,
    structuredProvenance :: InspectionProvenance
  }
  deriving (Eq, Show)

requestFromFields :: RequestDirectory -> [RequestField] -> WorkerRequest
requestFromFields directory = finish . foldl' apply (emptyWorkerRequest directory)
  where
    resolve "" = ""
    resolve path = resolveRequestPath directory path
    finish request = request
      { requestTargets = reverse (requestTargets request)
      , requestIncludes = reverse (requestIncludes request)
      , requestFiles = reverse (requestFiles request)
      , requestInjectVals = reverse (requestInjectVals request)
      , requestTurnTemplates = reverse (requestTurnTemplates request)
      , requestInspections = reverse (requestInspections request)
      }
    apply request field = case field of
      Input path -> request { requestFiles = resolve path : requestFiles request }
      OutputDir path -> request { requestOutDir = Just (resolve path) }
      Target name -> request { requestTarget = Just name }
      Targets names -> request { requestTargets = foldl' (flip (:)) (requestTargets request) names }
      Include path -> request { requestIncludes = resolveRequestPath directory path : requestIncludes request }
      BindGen generation -> request { requestBindGen = Just generation }
      SessionRoot path -> request { requestSessionRoot = Just (resolve path) }
      SessionIncarnation incarnation -> request { requestSessionIncarnation = Just incarnation }
      InjectVal name -> request { requestInjectVals = name : requestInjectVals request }
      Turn -> request { requestTurn = True }
      TurnTemplate kind path -> request
        { requestTurnTemplates = (kind, resolve path) : requestTurnTemplates request }
      TurnOut path -> request { requestTurnOut = Just (resolve path) }
      TurnVerdict verdict -> request { requestTurnVerdict = Just verdict }
      Classify -> request { requestClassify = True }
      ClassifyOut path -> request { requestClassifyOut = Just (resolve path) }
      CellPlan -> request { requestCellPlan = True }
      CheckSource -> request { requestCheckSource = True }
      CellTemplate path -> request { requestCellTemplate = Just (resolve path) }
      CellOut path -> request { requestCellOut = Just (resolve path) }
      HarnessProfile -> request { requestHarnessProfile = True }
      BuildProductsDir path -> request { requestBuildProductsDir = Just (resolve path) }
      ModuleCandidates path -> request { requestModuleCandidates = Just (resolve path) }
      CertifyHomeProducts -> request { requestCertifyHomeProducts = True }
      SessionArtifacts path -> request { requestSessionArtifacts = Just (resolve path) }
      DeclarationJoin path -> request { requestDeclarationJoin = Just (resolve path) }
      DeclarationJoinOut path -> request { requestDeclarationJoinOut = Just (resolve path) }
      InspectType expression -> request
        { requestInspections = InspectTypeOf expression : requestInspections request }
      InspectInfo name -> request
        { requestInspections = InspectNameInfo name : requestInspections request }
      InspectBrowse name -> request
        { requestInspections = InspectModule name False : requestInspections request }
      InspectBrowseExpanded name -> request
        { requestInspections = InspectModule name True : requestInspections request }
      InspectScopeBrowse -> request
        { requestInspections = InspectScope : requestInspections request }
      InspectBrowseBounded name expanded budget -> request
        { requestInspections = InspectModuleBounded name expanded budget : requestInspections request }
      InspectSearch query -> request
        { requestInspections = InspectTypeSearch query : requestInspections request }
      InspectSearchBounded query budget -> request
        { requestInspections = InspectTypeSearchBounded query budget : requestInspections request }
      InspectStructuredInfo query -> request
        { requestInspections = InspectStructuredInfoOf query : requestInspections request }
      InspectStructuredType query -> request
        { requestInspections = InspectStructuredTypeOf query : requestInspections request }
      InspectOut path -> request { requestInspectOut = Just (resolve path) }
      InspectTypeBatch path -> request { requestInspectTypeBatch = Just (resolve path) }
      RetainedGeneration identity generation -> request
        { requestRetainedGenerations =
            Map.insert identity generation (requestRetainedGenerations request) }
      ActivationPreview -> request { requestActivationPreview = True }
      InspectionStrict -> request { requestInspectionStrict = True }
      PortableOutput -> request { requestPortableOutput = True }
      EnsureExactInputs inputs -> request { requestEnsureExactInputs = Just (exact inputs) }
      WorldQuery query -> request { requestWorldQuery = Just query {worldQueryOutput=resolve (worldQueryOutput query)} }
      WorldCellPlan query -> request { requestWorldCellPlan = Just query {worldCellPlanOutput=resolve (worldCellPlanOutput query)} }
      WorldCellPrepare query -> request { requestWorldCellPrepare = Just (prepare query) }
    exact (ExactInputsRequest identity acquisition) = ExactInputsRequest identity $ case acquisition of
      ResidentExactInputs ref -> ResidentExactInputs ref
      CompleteExactInputs path -> CompleteExactInputs (resolve path)
      SuccessorExactInputs prior ref path -> SuccessorExactInputs prior ref (resolve path)
    prepare q = q
      { worldCellPrepareDirectory = resolve (worldCellPrepareDirectory q)
      , worldCellPrepareOutput = resolve (worldCellPrepareOutput q)
      , worldCellPrepareOperand = operand <$> worldCellPrepareOperand q }
    operand (WorldCellOperandRequest path digest semantic) = WorldCellOperandRequest (resolve path) digest semantic

workerRequestFlag :: String
workerRequestFlag = "--worker-request-v" ++ show workerRequestVersion

-- The launcher flag and byte framing describe the same grammar version.
workerRequestVersion :: Int
workerRequestVersion = 36

-- The daemon bounds the cwd and all argv payload bytes before reading their frames.
maxWorkerArgvBytes :: Int
maxWorkerArgvBytes = 16 * 1024 * 1024

workerRequestMagic :: BS.ByteString
workerRequestMagic = TE.encodeUtf8 (T.pack ("TPREQ" ++ replicate (3 - length version) '0' ++ version))
  where version = show workerRequestVersion

workerArgv :: [RequestField] -> [String]
workerArgv fields = [workerRequestFlag, encodeHex (encodeRequest fields)]

-- | Decode the worker's complete argv. The compiler boundary deliberately has
-- no command-line grammar: exactly one versioned payload is accepted.
workerRequestFromArgv :: [String] -> Either String (Maybe WorkerRequest)
workerRequestFromArgv [] = Right Nothing
workerRequestFromArgv [flag] | flag == workerRequestFlag = Left (workerRequestFlag ++ ": payload is required")
workerRequestFromArgv [flag, payload]
  | flag == workerRequestFlag && not (null (drop (maxWorkerArgvBytes - length flag) payload)) =
      Left "worker request: payload exceeds request frame limit"
  | flag == workerRequestFlag = Just <$> (decodeHex payload >>= decodeWorkerRequest ProcessDirectory)
workerRequestFromArgv _ = Left "worker requires exactly one versioned request"

-- Resolve transport paths during field projection. Preserve empty required
-- paths for admission and manifest-relative paths for their owning reader.
workerRequestFromBytes :: FilePath -> BS.ByteString -> Either String WorkerRequest
workerRequestFromBytes cwd
  | isAbsolute cwd = decodeWorkerRequest (FramedDirectory cwd)
  | otherwise = const (Left "worker requires absolute request directory")

-- Both transports enter here before field projection loses multiplicity.
decodeWorkerRequest :: RequestDirectory -> BS.ByteString -> Either String WorkerRequest
decodeWorkerRequest directory bytes = do
  (workload, jobs, capabilities, fields) <- decodeRequest bytes
  validateExactInputsFields fields
  validateCertificationFields fields
  pure ((requestFromFields directory fields)
    { requestWorkload = workload, requestCompilerJobs = jobs
    , requestCompilerCapabilities = capabilities })

-- Inspect the original fields: projection into WorkerRequest must not hide
-- duplicate operations or source/output authority beside a source-free exchange.
validateExactInputsFields :: [RequestField] -> Either String ()
validateExactInputsFields fields
  | null [() | EnsureExactInputs _ <- fields] && null [() | WorldQuery _ <- fields]
      && null [() | WorldCellPlan _ <- fields] && null [() | WorldCellPrepare _ <- fields] = Right ()
  | [EnsureExactInputs request] <- fields, validExactInputsRequest request = Right ()
  | [WorldQuery request] <- fields, validWorldQueryRequest request = Right ()
  | [WorldCellPlan request] <- fields, validWorldCellPlanRequest request = Right ()
  | [WorldCellPrepare request] <- fields, validWorldCellPrepareRequest request = Right ()
  | otherwise = Left "worker request: exact input acquisition must be source-free and exclusive"

validateCertificationFields :: [RequestField] -> Either String ()
validateCertificationFields fields
  | CertifyHomeProducts `notElem` fields = Right ()
  | length [() | Input _ <- fields] /= 1 =
      Left "home-product certification requires exactly one input"
  | all compatible fields = Right ()
  | otherwise = Left "home-product certification cannot be combined with another mode or injected products"
  where
    compatible field = case field of
      Input _ -> True
      OutputDir _ -> True
      Target _ -> True
      Targets _ -> True
      Include _ -> True
      SessionRoot _ -> True
      SessionArtifacts _ -> True
      HarnessProfile -> True
      BuildProductsDir _ -> True
      ModuleCandidates _ -> True
      RetainedGeneration _ _ -> True
      CertifyHomeProducts -> True
      _ -> False

type Parser a = BS.ByteString -> Either String (a, BS.ByteString)

decodeRequest :: BS.ByteString -> Either String (CompileWorkload, Int, Int, [RequestField])
decodeRequest bytes = do
  let (magic, body) = BS.splitAt 8 bytes
  if magic /= workerRequestMagic
    then Left "worker request: unsupported magic or version"
    else do
      (workloadTag, afterWorkload) <- pWord8 body
      workload <- case workloadTag of
        0 -> Right Foreground
        1 -> Right Preparation
        _ -> Left "worker request: invalid workload"
      (jobs, afterJobs) <- pWord32 afterWorkload
      (capabilities, afterCapabilities) <- pWord32 afterJobs
      if jobs == 0 || capabilities == 0
        then Left "worker request: execution grant must be positive"
        else pure ()
      (count, rest) <- pWord32 afterCapabilities
      (fields, trailing) <- pN (fromIntegral count) pField rest
      if BS.null trailing
        then Right (workload, fromIntegral jobs, fromIntegral capabilities, fields)
        else Left "worker request: trailing bytes"

encodeRequest :: [RequestField] -> BS.ByteString
encodeRequest fields = workerRequestMagic <> BS.singleton 0 <> putU32 1 <> putU32 1 <> putU32 (length fields) <> BS.concat (map encodeField fields)

encodeField :: RequestField -> BS.ByteString
encodeField field = case field of
  Input value -> taggedText 1 value
  OutputDir value -> taggedText 2 value
  Target value -> taggedText 3 value
  Targets values -> BS.singleton 4 <> putU32 (length values) <> BS.concat (map textFrame values)
  Include value -> taggedText 8 value
  BindGen value -> BS.singleton 11 <> putU64 value
  SessionRoot value -> taggedText 12 value
  SessionIncarnation value -> taggedText 44 value
  InjectVal value -> taggedText 13 value
  Turn -> BS.singleton 16
  TurnTemplate kind path -> BS.singleton 17 <> textFrame kind <> textFrame path
  TurnOut value -> taggedText 18 value
  TurnVerdict value -> taggedText 19 value
  Classify -> BS.singleton 20
  ClassifyOut value -> taggedText 21 value
  HarnessProfile -> BS.singleton 24
  BuildProductsDir value -> taggedText 25 value
  ModuleCandidates value -> taggedText 46 value
  CertifyHomeProducts -> BS.singleton 50
  SessionArtifacts value -> taggedText 49 value
  DeclarationJoin value -> taggedText 47 value
  DeclarationJoinOut value -> taggedText 48 value
  InspectType value -> taggedText 26 value
  InspectInfo value -> taggedText 27 value
  InspectOut value -> taggedText 28 value
  InspectBrowse value -> taggedText 29 value
  InspectBrowseExpanded value -> taggedText 30 value
  CellPlan -> BS.singleton 51
  CheckSource -> BS.singleton 52
  CellTemplate value -> taggedText 32 value
  CellOut value -> taggedText 33 value
  InspectSearch value -> taggedText 35 value
  InspectStructuredInfo query -> BS.singleton 36 <> encodeStructuredInspection query
  InspectStructuredType query -> BS.singleton 37 <> encodeStructuredInspection query
  RetainedGeneration identity generation ->
    BS.singleton 38 <> encodeSymbolIdentity identity <> putU64 generation
  InspectTypeBatch value -> taggedText 40 value
  ActivationPreview -> BS.singleton 41
  InspectionStrict -> BS.singleton 42
  PortableOutput -> BS.singleton 53
  EnsureExactInputs (ExactInputsRequest root acquisition) ->
    BS.singleton 57 <> textFrame root <> case acquisition of
      ResidentExactInputs reference -> BS.singleton 0 <> textFrame reference
      CompleteExactInputs manifest -> BS.singleton 1 <> textFrame manifest
      SuccessorExactInputs predecessor reference manifest ->
        BS.singleton 2 <> textFrame predecessor <> textFrame reference <> textFrame manifest
  WorldCellPlan request -> BS.singleton 64
    <> worldCellPlanIdentity request <> encodeWorldCellSyntax (worldCellPlanSyntax request)
    <> encodeWorldCellRecipe (worldCellPlanRecipe request)
    <> encodeWorldCellOperandIdentity (worldCellPlanOperand request) <> textFrame (worldCellPlanOutput request)
  WorldCellPrepare request -> BS.singleton 60
    <> textFrame (worldCellPrepareIdentity request) <> textFrame (worldCellPrepareRealization request)
    <> encodeWorldCellRecipe (worldCellPrepareRecipe request)
    <> encodeWorldCellOperand (worldCellPrepareOperand request)
    <> putU32 (BS.length (worldCellPreparePlan request)) <> worldCellPreparePlan request
    <> worldCellPrepareAdmission request <> putU64 (worldCellPrepareDefiningScope request)
    <> putU32 (length (worldCellPrepareSlots request)) <> foldMap encodeWorldCellSlot (worldCellPrepareSlots request)
    <> textFrame (worldCellPrepareDirectory request) <> textFrame (worldCellPrepareOutput request)
    <> foldMap (\offer -> putU32 (length offer) <> BS.concat [digest <> putU64 bytes | (digest,bytes) <- offer])
         [worldCellPrepareRowOffer request,worldCellPrepareFileOffer request]
  WorldQuery request -> BS.singleton 58
    <> textFrame (worldQueryIdentity request) <> textFrame (worldQueryRealization request)
    <> encodeWorldQueryQuestion (worldQueryQuestion request) <> textFrame (worldQueryOutput request)
  InspectScopeBrowse -> BS.singleton 43
  InspectBrowseBounded value expanded budget ->
    BS.singleton 62 <> textFrame value <> BS.singleton (if expanded then 1 else 0) <> putU32 budget
  InspectSearchBounded value budget -> BS.singleton 63 <> textFrame value <> putU32 budget

encodeWorldCellOperandIdentity :: Maybe BS.ByteString -> BS.ByteString
encodeWorldCellOperandIdentity Nothing = BS.singleton 0
encodeWorldCellOperandIdentity (Just semantic) = BS.singleton 1 <> semantic

pWorldCellOperandIdentity :: BS.ByteString -> Either String (Maybe BS.ByteString,BS.ByteString)
pWorldCellOperandIdentity bytes = case BS.uncons bytes of
  Just (0,rest) -> Right (Nothing,rest)
  Just (1,rest) | BS.length rest >= 32 ->
    let (semantic,remaining) = BS.splitAt 32 rest in Right (Just semantic,remaining)
  _ -> Left "worker request: invalid cell operand identity"

encodeWorldCellOperand :: Maybe WorldCellOperandRequest -> BS.ByteString
encodeWorldCellOperand Nothing = BS.singleton 0
encodeWorldCellOperand (Just (WorldCellOperandRequest path sha semantic)) = BS.singleton 1 <> textFrame path <> sha <> semantic

pWorldCellOperand :: BS.ByteString -> Either String (Maybe WorldCellOperandRequest,BS.ByteString)
pWorldCellOperand bytes = case BS.uncons bytes of
  Just (0,rest) -> Right (Nothing,rest)
  Just (1,rest) -> do
    (path,afterPath) <- pCellText 65536 rest
    if BS.length afterPath < 64 then Left "worker request: truncated cell operand seals" else pure ()
    let (sha,afterSha) = BS.splitAt 32 afterPath
    let (semantic,remaining) = BS.splitAt 32 afterSha
    Right (Just (WorldCellOperandRequest path sha semantic),remaining)
  _ -> Left "worker request: invalid cell operand tag"

encodeSymbolIdentity :: SymbolIdentity -> BS.ByteString
encodeSymbolIdentity identity =
  textFrame (T.unpack (symbolUnit identity))
    <> textFrame (T.unpack (symbolModule identity))
    <> textFrame (T.unpack (symbolNamespace identity))
    <> textFrame (T.unpack (symbolOccurrence identity))
    <> encodeMaybeText (symbolRecordParent identity)

encodeMaybeText :: Maybe T.Text -> BS.ByteString
encodeMaybeText Nothing = BS.singleton 0
encodeMaybeText (Just value) = BS.singleton 1 <> textFrame (T.unpack value)

encodeWorldCellSyntax :: WorldCellSyntax -> BS.ByteString
encodeWorldCellSyntax (WorldCellSyntax imports declaration) =
  putU32 (length imports) <> foldMap textFrame imports
    <> maybe (BS.singleton 0) ((BS.singleton 1 <>) . textFrame) declaration

encodeWorldCellRecipe :: WorldCellRecipe -> BS.ByteString
encodeWorldCellRecipe recipe = textFrame (worldCellSource recipe) <> encodeWorldEnvironment recipe

encodeWorldEnvironment :: WorldCellRecipe -> BS.ByteString
encodeWorldEnvironment (WorldCellRecipe _ template) = BS.cons 0 (textFrame template)
encodeWorldEnvironment (ResidentWorldCell _ header row) = BS.cons 1 (textFrame header <> textFrame row)


encodeWorldCellSlot :: (Word64,PlannedCellSlot) -> BS.ByteString
encodeWorldCellSlot (ordinal,slot) = putU64 ordinal <> case slot of
  PlannedPrologue generation -> BS.singleton 0 <> putU64 generation
  PlannedDeclaration generation -> BS.singleton 1 <> putU64 generation
  PlannedBind generation -> BS.singleton 2 <> putU64 generation
  PlannedExpression -> BS.singleton 3

encodeWorldQueryQuestion :: WorldQueryQuestion -> BS.ByteString
encodeWorldQueryQuestion question = case question of
  WorldPublicModuleQuery (WorldPublicInfo query) -> BS.singleton 0 <> encodeStructuredInspection query
  WorldPublicModuleQuery (WorldPublicType query) -> BS.singleton 1 <> encodeStructuredInspection query
  WorldScopedQuery query -> case query of
    WorldObservationInfo name -> BS.singleton 2 <> encodeStructuredInspection name
    WorldObservationType name -> BS.singleton 3 <> encodeStructuredInspection name
    WorldObservationRowFit name owner -> BS.singleton 4 <> encodeStructuredInspection name <> textFrame owner
    WorldObservationExpression provenance expression -> BS.singleton 5 <> pin provenance <> textFrame expression
    WorldObservationTypeSearch provenance expression limit -> BS.singleton 6 <> pin provenance <> textFrame expression <> putU32 limit
  where pin provenance = putU64 (inspectionGeneration provenance) <> textFrame (inspectionFingerprint provenance)

pWorldQueryQuestion :: Parser WorldQueryQuestion
pWorldQueryQuestion input = do
  (tag,afterTag) <- pWord8 input
  case tag of
    0 -> public WorldPublicInfo afterTag
    1 -> public WorldPublicType afterTag
    2 -> scoped WorldObservationInfo afterTag
    3 -> scoped WorldObservationType afterTag
    4 -> do
      (name,afterName) <- pStructuredInspection afterTag
      (owner,afterOwner) <- pText afterName
      pure (WorldScopedQuery (WorldObservationRowFit name owner),afterOwner)
    5 -> do
      (provenance,afterPin) <- pin afterTag
      (expression,afterExpression) <- pText afterPin
      pure (WorldScopedQuery (WorldObservationExpression provenance expression),afterExpression)
    6 -> do
      (provenance,afterPin) <- pin afterTag
      (expression,afterExpression) <- pText afterPin
      (limit,afterLimit) <- pWord32 afterExpression
      pure (WorldScopedQuery (WorldObservationTypeSearch provenance expression (fromIntegral limit)),afterLimit)
    _ -> Left "worker request: invalid world query question"
  where
    public constructor bytes = do
      (name,rest) <- pStructuredInspection bytes
      pure (WorldPublicModuleQuery (constructor name),rest)
    scoped constructor bytes = do
      (name,rest) <- pStructuredInspection bytes
      pure (WorldScopedQuery (constructor name),rest)
    pin bytes = do
      (generation,afterGeneration) <- pWord64 bytes
      (fingerprint,rest) <- pText afterGeneration
      pure (InspectionProvenance generation fingerprint,rest)

encodeStructuredInspection :: StructuredInspection -> BS.ByteString
encodeStructuredInspection query =
  encodeExactNameInspection (ExactNameInspection (structuredScope query) (structuredNamespace query) (structuredName query))
    <> putU64 (inspectionGeneration (structuredProvenance query))
    <> textFrame (inspectionFingerprint (structuredProvenance query))

encodeExactNameInspection :: ExactNameInspection -> BS.ByteString
encodeExactNameInspection query =
  encodeScope (exactNameScope query)
    <> BS.singleton (case exactNameNamespace query of
      StructuredAnyName -> 0; StructuredValueName -> 1; StructuredTypeName -> 2
      StructuredConstructorName -> 3; StructuredFieldName -> 4)
    <> textFrame (exactNameQuery query)
  where
    encodeScope scope = case scope of
      StructuredCurrentScope -> BS.singleton 0
      StructuredPublicModule moduleName -> BS.singleton 1 <> textFrame moduleName

taggedText :: Word8 -> String -> BS.ByteString
taggedText tag value = BS.singleton tag <> textFrame value

textFrame :: String -> BS.ByteString
textFrame value = let bytes = TE.encodeUtf8 (T.pack value) in putU32 (BS.length bytes) <> bytes

putU32 :: Int -> BS.ByteString
putU32 value = BS.pack
  [ fromIntegral (value `shiftR` 0)
  , fromIntegral (value `shiftR` 8)
  , fromIntegral (value `shiftR` 16)
  , fromIntegral (value `shiftR` 24)
  ]

putU64 :: Word64 -> BS.ByteString
putU64 value = BS.pack [fromIntegral (value `shiftR` shift) | shift <- [0, 8 .. 56]]

encodeHex :: BS.ByteString -> String
encodeHex = concatMap byteHex . BS.unpack
  where
    digits = "0123456789abcdef"
    byteHex byte = [digits !! fromIntegral (byte `div` 16), digits !! fromIntegral (byte `mod` 16)]

pField :: Parser RequestField
pField bytes = do
  (tag, rest) <- pWord8 bytes
  case tag of
    1  -> mapParser Input pText rest
    2  -> mapParser OutputDir pText rest
    3  -> mapParser Target pText rest
    4  -> do
      (count, rest') <- pWord32 rest
      mapParser Targets (pN (fromIntegral count) pText) rest'
    5  -> retired tag
    6  -> Left "retired worker request field tag: 6"
    7  -> retired tag
    8  -> mapParser Include pText rest
    9  -> retired tag
    10 -> retired tag
    11 -> mapParser BindGen pWord64 rest
    12 -> mapParser SessionRoot pText rest
    13 -> mapParser InjectVal pText rest
    44 -> mapParser SessionIncarnation pText rest
    14 -> retired tag
    16 -> Right (Turn, rest)
    17 -> do
      (kind, rest') <- pText rest
      (path, rest'') <- pText rest'
      Right (TurnTemplate kind path, rest'')
    18 -> mapParser TurnOut pText rest
    19 -> mapParser TurnVerdict pText rest
    20 -> Right (Classify, rest)
    21 -> mapParser ClassifyOut pText rest
    24 -> Right (HarnessProfile, rest)
    25 -> mapParser BuildProductsDir pText rest
    46 -> mapParser ModuleCandidates pText rest
    50 -> Right (CertifyHomeProducts, rest)
    49 -> mapParser SessionArtifacts pText rest
    47 -> mapParser DeclarationJoin pText rest
    48 -> mapParser DeclarationJoinOut pText rest
    26 -> mapParser InspectType pText rest
    27 -> mapParser InspectInfo pText rest
    28 -> mapParser InspectOut pText rest
    29 -> mapParser InspectBrowse pText rest
    30 -> mapParser InspectBrowseExpanded pText rest
    51 -> Right (CellPlan, rest)
    52 -> Right (CheckSource, rest)
    31 -> retired tag
    32 -> mapParser CellTemplate pText rest
    33 -> mapParser CellOut pText rest
    34 -> retired tag
    35 -> mapParser InspectSearch pText rest
    36 -> mapParser InspectStructuredInfo pStructuredInspection rest
    37 -> mapParser InspectStructuredType pStructuredInspection rest
    38 -> do
      (identity, rest') <- pSymbolIdentity rest
      (generation, rest'') <- pWord64 rest'
      Right (RetainedGeneration identity generation, rest'')
    39 -> Left "retired worker request field tag: 39"
    40 -> mapParser InspectTypeBatch pText rest
    41 -> Right (ActivationPreview, rest)
    42 -> Right (InspectionStrict, rest)
    53 -> Right (PortableOutput, rest)
    57 -> do
      (root, afterRoot) <- pText rest
      (kind, afterKind) <- pWord8 afterRoot
      (acquisition, afterValue) <- case kind of
        0 -> mapParser ResidentExactInputs pText afterKind
        1 -> mapParser CompleteExactInputs pText afterKind
        2 -> do
          (predecessor, afterPredecessor) <- pText afterKind
          (reference, afterReference) <- pText afterPredecessor
          (manifest, remaining) <- pText afterReference
          Right (SuccessorExactInputs predecessor reference manifest, remaining)
        _ -> Left "worker request: invalid exact input acquisition tag"
      let request = ExactInputsRequest root acquisition
      if validExactInputsRequest request then Right (EnsureExactInputs request, afterValue)
        else Left "worker request: invalid exact input reference"
    43 -> Right (InspectScopeBrowse, rest)
    62 -> do
      (name, afterName) <- pText rest
      (expandedTag, afterExpanded) <- pWord8 afterName
      expanded <- case expandedTag of
        0 -> Right False
        1 -> Right True
        _ -> Left "worker request: invalid bounded-browse expansion flag"
      (budget, afterBudget) <- pWord32 afterExpanded
      bounded "module browse" (InspectBrowseBounded name expanded . fromIntegral) budget afterBudget
    63 -> do
      (query, afterQuery) <- pText rest
      (budget, afterBudget) <- pWord32 afterQuery
      bounded "type search" (InspectSearchBounded query . fromIntegral) budget afterBudget
    58 -> do
      (root, afterRoot) <- pText rest
      (reference, afterReference) <- pText afterRoot
      (question,afterQuestion) <- pWorldQueryQuestion afterReference
      (output,afterOutput) <- pText afterQuestion
      let request = WorldQueryRequest root reference question output
      if validWorldQueryRequest request then Right (WorldQuery request,afterOutput)
        else Left "worker request: invalid world query"
    59 -> retired tag
    64 -> do
      let (root,a) = BS.splitAt 32 rest
      (imports,afterImports) <- pCellList maxBound 5 pText a
      (declaration,b) <- case BS.uncons afterImports of
        Just (0,next) -> Right (Nothing,next)
        Just (1,next) -> do
          (name,afterName) <- pText next
          Right (Just name,afterName)
        _ -> Left "worker request: invalid cell declaration module"
      (recipe,c) <- pWorldCellRecipe b
      (operand,afterOperand) <- pWorldCellOperandIdentity c
      (output,d) <- pCellText 65536 afterOperand
      let request = WorldCellPlanRequest root (WorldCellSyntax imports declaration) recipe operand output
      if validWorldCellPlanRequest request then Right (WorldCellPlan request,d)
        else Left "worker request: invalid world cell plan"
    60 -> do
      (root,a) <- pCellText 64 rest
      (reference,b) <- pText a
      (recipe,c) <- pWorldCellRecipe b
      (operand,afterOperand) <- pWorldCellOperand c
      (plan,d) <- pCellFrame (8 * 1024 * 1024) afterOperand
      if BS.length d < 32 then Left "worker request: truncated cell admission" else pure ()
      let (admission,e) = BS.splitAt 32 d
      (definingScope,afterScope) <- pWord64 e
      (slots,f) <- pCellList 10000 9 pWorldCellSlot afterScope
      (directory,g) <- pCellText 65536 f
      (output,h) <- pCellText 65536 g
      let parseOffer = pCellList (maxWorkerArgvBytes `div` (2 * 40)) 40 pOfferEntry
      (rowOffer,afterRows) <- parseOffer h
      (fileOffer,remaining) <- parseOffer afterRows
      let request = WorldCellPrepareRequest root reference recipe operand plan admission definingScope slots directory output rowOffer fileOffer
      if validWorldCellPrepareRequest request then Right (WorldCellPrepare request,remaining)
        else Left "worker request: invalid held world cell preparation"
    45 -> retired tag
    _  -> Left ("worker request: unknown field tag " ++ show tag)
  where
    retired tag = Left ("worker request: retired field tag " ++ show tag)
    bounded label build budget afterBudget
      | budget == 0 = Left ("worker request: " ++ label ++ " budget must be positive")
      | otherwise = Right (build budget, afterBudget)

-- Check operational bounds before decoding UTF-8 or allocating collections.
pCellFrame :: Int -> Parser BS.ByteString
pCellFrame limit bytes = do
  (value,rest) <- pFrame bytes
  if BS.length value <= limit then Right (value,rest)
    else Left "worker request: cell field exceeds operational bound"

pCellText :: Int -> Parser String
pCellText limit bytes = do
  (value,rest) <- pCellFrame limit bytes
  case TE.decodeUtf8' value of
    Left _ -> Left "worker request: invalid cell UTF-8"
    Right text -> Right (T.unpack text,rest)

pCellList :: Int -> Int -> Parser a -> Parser [a]
pCellList limit minimumBytes item bytes = do
  (count,rest) <- pWord32 bytes
  if toInteger count > toInteger limit || toInteger count > toInteger (BS.length rest `div` minimumBytes)
    then Left "worker request: cell collection exceeds operational bound or remaining bytes"
    else pN (fromIntegral count) item rest

pWorldCellRecipe :: Parser WorldCellRecipe
pWorldCellRecipe bytes = do
  (source,a) <- pCellText (2 * 1024 * 1024) bytes
  (tag,b) <- pWord8 a
  let limit = 2 * 1024 * 1024
  (header,c) <- pCellText limit b
  case tag of
    0 -> Right (WorldCellRecipe source header,c)
    1 -> do
      (row,d) <- pCellText (limit - BS.length (TE.encodeUtf8 (T.pack header))) c
      Right (ResidentWorldCell source header row,d)
    _ -> Left "worker request: unknown World cell environment"

pOfferEntry :: Parser (BS.ByteString,Word64)
pOfferEntry bytes = do
  let (digest,afterDigest) = BS.splitAt 32 bytes
  (size,remaining) <- pWord64 afterDigest
  pure ((digest,size),remaining)

pWorldCellSlot :: Parser (Word64,PlannedCellSlot)
pWorldCellSlot bytes = do
  (ordinal,a) <- pWord64 bytes
  (tag,b) <- pWord8 a
  case tag of
    0 -> numbered ordinal PlannedPrologue b
    1 -> numbered ordinal PlannedDeclaration b
    2 -> numbered ordinal PlannedBind b
    3 -> Right ((ordinal,PlannedExpression),b)
    _ -> Left "worker request: invalid cell reservation tag"
  where
    numbered ordinal constructor input = do
      (generation,rest) <- pWord64 input
      Right ((ordinal,constructor generation),rest)

mapParser :: (a -> b) -> Parser a -> Parser b
mapParser f parser bytes = do
  (value, rest) <- parser bytes
  Right (f value, rest)

pStructuredInspection :: Parser StructuredInspection
pStructuredInspection bytes = do
  (ExactNameInspection scope namespace name, rest) <- pExactNameInspection bytes
  (generation, rest') <- pWord64 rest
  (fingerprint, trailing) <- pText rest'
  Right (StructuredInspection scope namespace name (InspectionProvenance generation fingerprint), trailing)

pExactNameInspection :: Parser ExactNameInspection
pExactNameInspection bytes = do
  (scopeTag, rest) <- pWord8 bytes
  (scope, rest') <- case scopeTag of
    0 -> Right (StructuredCurrentScope, rest)
    1 -> mapParser StructuredPublicModule pText rest
    _ -> Left ("worker request: unknown structured inspection scope " ++ show scopeTag)
  (namespaceTag, rest'') <- pWord8 rest'
  namespace <- case namespaceTag of
    0 -> Right StructuredAnyName
    1 -> Right StructuredValueName
    2 -> Right StructuredTypeName
    3 -> Right StructuredConstructorName
    4 -> Right StructuredFieldName
    _ -> Left ("worker request: unknown structured inspection namespace " ++ show namespaceTag)
  (name, rest''') <- pText rest''
  Right (ExactNameInspection scope namespace name, rest''')

pSymbolIdentity :: Parser SymbolIdentity
pSymbolIdentity bytes = do
  (unit, r1) <- pText bytes
  (modul, r2) <- pText r1
  (namespace, r3) <- pText r2
  (occurrence, r4) <- pText r3
  (recordParent, r5) <- pMaybeText r4
  Right
    ( SymbolIdentity (T.pack unit) (T.pack modul) (T.pack namespace) (T.pack occurrence)
        (T.pack <$> recordParent)
    , r5
    )

pMaybeText :: Parser (Maybe String)
pMaybeText bytes = do
  (tag, rest) <- pWord8 bytes
  case tag of
    0 -> Right (Nothing, rest)
    1 -> mapParser Just pText rest
    _ -> Left ("worker request: unknown optional-text tag " ++ show tag)

pN :: Int -> Parser a -> Parser [a]
pN count parser = go count []
  where
    go 0 acc bytes = Right (reverse acc,bytes)
    go n acc bytes = do
      (value,rest) <- parser bytes
      go (n - 1) (value : acc) rest

pWord8 :: Parser Word8
pWord8 bytes = case BS.uncons bytes of
  Nothing -> Left "worker request: truncated field tag"
  Just pair -> Right pair

pWord32 :: Parser Word32
pWord32 bytes
  | BS.length bytes < 4 = Left "worker request: truncated u32"
  | otherwise =
      let b0 = BS.index bytes 0
          b1 = BS.index bytes 1
          b2 = BS.index bytes 2
          b3 = BS.index bytes 3
          value = fromIntegral b0
            .|. (fromIntegral b1 `shiftL` 8)
            .|. (fromIntegral b2 `shiftL` 16)
            .|. (fromIntegral b3 `shiftL` 24)
      in Right (value, BS.drop 4 bytes)

pWord64 :: Parser Word64
pWord64 bytes
  | BS.length bytes < 8 = Left "worker request: truncated u64"
  | otherwise =
      let octets = zip [0, 8 .. 56] (BS.unpack (BS.take 8 bytes))
          value = foldr (\(shift, byte) acc -> acc .|. (fromIntegral byte `shiftL` shift)) 0 octets
      in Right (value, BS.drop 8 bytes)

pFrame :: Parser BS.ByteString
pFrame bytes = do
  (len, rest) <- pWord32 bytes
  let count = fromIntegral len
  if BS.length rest < count
    then Left "worker request: truncated frame"
    else Right (BS.take count rest, BS.drop count rest)

pText :: Parser String
pText bytes = do
  (frame, rest) <- pFrame bytes
  case TE.decodeUtf8' frame of
    Left err -> Left ("worker request: invalid UTF-8: " ++ show err)
    Right value -> Right (T.unpack value, rest)

decodeHex :: String -> Either String BS.ByteString
decodeHex input
  | odd (length input) = Left "worker request: hex payload has odd length"
  | otherwise = BS.pack <$> pairs input
  where
    pairs [] = Right []
    pairs (hi : lo : rest)
      | isHexDigit hi && isHexDigit lo =
          let byte = fromIntegral (digitToInt hi * 16 + digitToInt lo)
          in (byte :) <$> pairs rest
      | otherwise = Left "worker request: hex payload contains a non-hex digit"
    pairs _ = Left "worker request: hex payload has odd length"

sourceInput :: SourceRequest -> FilePath
sourceInput = payloadSourceInput

sourceAdditionalInputs :: SourceRequest -> [FilePath]
sourceAdditionalInputs = payloadSourceAdditionalInputs

turnSourceRequest :: TurnRequest -> SourceRequest
turnSourceRequest = payloadTurnSourceRequest

turnOutput :: TurnRequest -> FilePath
turnOutput = payloadTurnOutput

turnVerdict :: TurnRequest -> Maybe String
turnVerdict = payloadTurnVerdict

classificationSources :: ClassificationRequest -> [FilePath]
classificationSources = payloadClassificationSources

classificationOutput :: ClassificationRequest -> FilePath
classificationOutput = payloadClassificationOutput

inspectionInputs :: InspectionPayload -> [(FilePath, InspectionRequest)]
inspectionInputs = payloadInspectionInputs

inspectionOutput :: InspectionPayload -> FilePath
inspectionOutput = payloadInspectionOutput

inspectionBatch :: InspectionPayload -> Maybe FilePath
inspectionBatch = payloadInspectionBatch

inspectionStrict :: InspectionPayload -> Bool
inspectionStrict = payloadInspectionStrict

cellSourceRequest :: CellRequest -> SourceRequest
cellSourceRequest = payloadCellSourceRequest

cellTemplate :: CellRequest -> FilePath
cellTemplate = payloadCellTemplate

cellOutput :: CellRequest -> FilePath
cellOutput = payloadCellOutput

sourceProductSource :: SourceProductRequest -> SourceRequest
sourceProductSource = payloadSourceProductSource
sourceProductOutput :: SourceProductRequest -> SourceOutput
sourceProductOutput = payloadSourceProductOutput
sourceOutputKind :: SourceOutput -> SourceOutputKind
sourceOutputKind output = case output of
  NativeSourceOutput _ _ -> ProduceNativeOriginals
  CertifiedSourceOutput _ _ -> CertifyHomeOriginals
  PortableSourceOutput _ _ -> ProducePortableExecutable
sourceOutputDirectory :: SourceOutput -> Maybe FilePath
sourceOutputDirectory output = case output of
  NativeSourceOutput directory _ -> directory
  CertifiedSourceOutput directory _ -> directory
  PortableSourceOutput directory _ -> Just directory
sourceOutputTargets :: SourceOutput -> NonEmpty String
sourceOutputTargets output = case output of
  NativeSourceOutput _ targets -> targets
  CertifiedSourceOutput _ targets -> targets
  PortableSourceOutput _ targets -> targets
turnTemplates :: TurnRequest -> [(String,FilePath)]
turnTemplates = payloadTurnTemplates
turnOutputDirectory :: TurnRequest -> Maybe FilePath
turnOutputDirectory = payloadTurnOutputDirectory
cellTemplates :: CellRequest -> [(String,FilePath)]
cellTemplates = payloadCellTemplates
cellOutputDirectory :: CellRequest -> Maybe FilePath
cellOutputDirectory = payloadCellOutputDirectory
inspectionOutputDirectory :: InspectionPayload -> Maybe FilePath
inspectionOutputDirectory = payloadInspectionOutputDirectory
classificationOutputDirectory :: ClassificationRequest -> Maybe FilePath
classificationOutputDirectory = payloadClassificationOutputDirectory
admittedOutputDirectory :: AdmittedWorkerRequest -> Maybe FilePath
admittedOutputDirectory request = case admittedRequestOperation request of
  AdmittedSourcePayload source -> sourceOutputDirectory (sourceProductOutput source)
  AdmittedTurnPayload turn -> turnOutputDirectory turn
  AdmittedActivationPreviewPayload turn -> turnOutputDirectory turn
  AdmittedCellPlanPayload cell -> cellOutputDirectory cell
  AdmittedInspectionPayload inspection -> inspectionOutputDirectory inspection
  AdmittedClassificationPayload classification -> classificationOutputDirectory classification
  _ -> Nothing
admittedTurnTemplates :: AdmittedRequestOperation -> [(String,FilePath)]
admittedTurnTemplates operation = case operation of
  AdmittedTurnPayload turn -> turnTemplates turn
  AdmittedActivationPreviewPayload turn -> turnTemplates turn
  AdmittedCellPlanPayload cell -> cellTemplates cell
  _ -> []

pattern AdmittedEnsureExactInputs :: ExactInputsRequest -> AdmittedRequestOperation
pattern AdmittedEnsureExactInputs request <- AdmittedEnsureExactInputsPayload request
pattern AdmittedWorldQuery :: WorldQueryRequest -> AdmittedRequestOperation
pattern AdmittedWorldQuery request <- AdmittedWorldQueryPayload request
pattern AdmittedWorldCellPlan :: WorldCellPlanRequest -> AdmittedRequestOperation
pattern AdmittedWorldCellPlan request <- AdmittedWorldCellPlanPayload request
pattern AdmittedWorldCellPrepare :: WorldCellPrepareRequest -> AdmittedRequestOperation
pattern AdmittedWorldCellPrepare request <- AdmittedWorldCellPreparePayload request
pattern AdmittedSource :: SourceProductRequest -> AdmittedRequestOperation
pattern AdmittedSource request <- AdmittedSourcePayload request
pattern AdmittedTurn :: TurnRequest -> AdmittedRequestOperation
pattern AdmittedTurn request <- AdmittedTurnPayload request
pattern AdmittedActivationPreview :: TurnRequest -> AdmittedRequestOperation
pattern AdmittedActivationPreview request <- AdmittedActivationPreviewPayload request
pattern AdmittedClassification :: ClassificationRequest -> AdmittedRequestOperation
pattern AdmittedClassification request <- AdmittedClassificationPayload request
pattern AdmittedInspection :: InspectionPayload -> AdmittedRequestOperation
pattern AdmittedInspection request <- AdmittedInspectionPayload request
pattern AdmittedCellPlan :: CellRequest -> AdmittedRequestOperation
pattern AdmittedCellPlan request <- AdmittedCellPlanPayload request
pattern AdmittedSourceCheck :: SourceRequest -> AdmittedRequestOperation
pattern AdmittedSourceCheck request <- AdmittedSourceCheckPayload request
pattern AdmittedDeclaration :: FilePath -> FilePath -> AdmittedRequestOperation
pattern AdmittedDeclaration manifest output <- AdmittedDeclarationPayload manifest output
{-# COMPLETE AdmittedEnsureExactInputs, AdmittedWorldQuery, AdmittedWorldCellPlan, AdmittedWorldCellPrepare, AdmittedSource, AdmittedTurn, AdmittedActivationPreview, AdmittedClassification, AdmittedInspection, AdmittedCellPlan, AdmittedSourceCheck, AdmittedDeclaration #-}
