module Tidepool.TypedSegment.Types where

import Control.Exception (Exception)
import Tidepool.DiagJson (Diag)
import qualified Crypto.Hash.SHA256 as SHA256
import qualified Data.ByteString as BS
import Data.Char (isHexDigit)
import Data.List (nub)
import Data.Maybe (mapMaybe)
import qualified Data.Text as Text
import qualified Data.Text.Encoding as Text
import Data.Word (Word64)
import GHC.Core (CoreBind, CoreExpr, Bind(..))
import GHC.Core.FVs (exprFreeVars)
import GHC.Core.Type (Type)
import GHC.Types.Fixity (Fixity)
import GHC.Types.Id (Id, idType)
import GHC.Types.Unique.Set (elementOfUniqSet)
import GHC.Unit.Module (Module, ModuleName)
import Numeric (showHex)

-- The source factory reserves this qualifier before the authored frontend.
-- Rendered source and its existing recipe bind it; it grants no Core authority.
newtype GeneratedSegmentOperations = GeneratedSegmentOperations
  { generatedSegmentQualifier :: ModuleName
  } deriving (Eq, Show)

-- Only the source renderer can introduce the protected checker import.
-- This qualifier selects syntax. The selected source and Id are checked again
-- against the compiler input and the current HOME interface before capture.
data SegmentChecker = LocalChecker | WorldBindings | ShippedChecker ModuleName
  deriving (Eq, Show)

typedSegmentUsesWorldEnvironment :: TypedSegmentPlan -> Bool
typedSegmentUsesWorldEnvironment = (/= LocalChecker) . typedSegmentChecker

checkerModuleName :: String
checkerModuleName = "Tidepool.Internal.CellExpression"

-- Reservations are inputs to the compiler transformation, not derived from
-- simplified groups. The complete ordered plan has one semantic identity.
data TypedSegmentPlan = TypedSegmentPlan
  { typedSegmentPlanRoot :: String
  , typedSegmentChecker :: SegmentChecker
  , typedSegmentPlanItems :: [TypedItemPlan]
  , typedSegmentReservationDigest :: String
  , typedSegmentPlanDigest :: String
  } deriving (Eq, Show)

data TypedItemPlan = TypedItemPlan
  { plannedItemOrdinal :: Int
  , plannedItemEntry :: String
  , plannedItemPlacement :: TypedItemPlacement
  , plannedItemBody :: TypedItemBody
  } deriving (Eq, Show)

data TypedItemPlacement = ValuePlacement Word64 | ExpressionPlacement
  deriving (Eq, Show)

plannedItemGeneration :: TypedItemPlan -> Maybe Word64
plannedItemGeneration item = case plannedItemPlacement item of
  ValuePlacement generation -> Just generation
  ExpressionPlacement -> Nothing

data TypedItemBody
  = ActionItem String String String [String] -- step, probe, marker, authored binders
  | LetItem String [String]                 -- unit sibling marker, complete local group
  | ObservationItem String                 -- original occurrence probe
  deriving (Eq, Show)

typedSegmentPlan :: String -> String -> [TypedItemPlan]
  -> Either TypedSegmentFailure TypedSegmentPlan
typedSegmentPlan = typedSegmentPlanWithChecker LocalChecker

typedSegmentPlanWithChecker :: SegmentChecker -> String -> String -> [TypedItemPlan]
  -> Either TypedSegmentFailure TypedSegmentPlan
typedSegmentPlanWithChecker checker reservation root items = do
  unlessPlan (length reservation == 64 && all isHexDigit reservation) InvalidReservationDigest
  unlessPlan (not (null root) && not (null items)) EmptySegmentPlan
  let ordinals = map plannedItemOrdinal items
      generations = mapMaybe plannedItemGeneration items
      reserved = root : concatMap reservedNames items
  unlessPlan (all (>= 0) ordinals && unique ordinals) InvalidItemOrdinals
  unlessPlan (all (> 0) generations && unique generations) InvalidItemGenerations
  unlessPlan (all (not . null) reserved && unique reserved) InvalidReservedNames
  unlessPlan (all validBody items) InvalidItemCaptures
  let digest = hex (SHA256.hash (BS.concat (map frame
        (["tidepool-typed-segment-plan-v2", reservation, root] ++ concatMap fields items))))
  pure (TypedSegmentPlan root checker items reservation digest)
  where
    unique values = length values == length (nub values)
    unlessPlan condition failure = if condition then Right () else Left failure
    reservedNames item = plannedItemEntry item : case plannedItemBody item of
      ActionItem step probe marker _ -> [step, probe, marker]
      LetItem marker _ -> [marker]
      ObservationItem probe -> [probe, probe ++ "_unit"]
    validBody item = case (plannedItemPlacement item, plannedItemBody item) of
      (ValuePlacement _, ActionItem _ _ _ names) -> all (not . null) names && unique names
      (ValuePlacement _, LetItem _ names) -> all (not . null) names && unique names
      (ExpressionPlacement, ObservationItem _) -> True
      _ -> False
    fields item = [show (plannedItemOrdinal item), plannedItemEntry item,
        maybe "" show (plannedItemGeneration item)] ++ case plannedItemBody item of
      ActionItem step probe marker names -> ["action", step, probe, marker, show (length names)] ++ names
      LetItem marker names -> ["let", marker, show (length names)] ++ names
      ObservationItem probe -> ["observation", probe]
    frame value = let bytes = Text.encodeUtf8 (Text.pack value)
      in Text.encodeUtf8 (Text.pack (show (BS.length bytes) ++ ":")) <> bytes
    hex = concatMap (\byte -> let rendered = showHex byte "" in
      replicate (2 - length rendered) '0' ++ rendered) . BS.unpack

-- Only the successful frontend/extraction owner constructs these products.
-- The item sequence retains the predecessor chain of the checked expression.
data TypedSegment = TypedSegment
  { typedSegmentOwner :: Module
  , typedSegmentItems :: [TypedItem]
  , typedSegmentAuxiliaryRoots :: [CoreBind]
  }

-- Capture types and input substitutions are proved before whole-module
-- desugaring. Executable closure is issued only against that module's actual
-- binding graph; pending roots cannot be returned as prepared products.
data PendingTypedSegment = PendingTypedSegment
  { pendingSegmentValue :: TypedSegment
  , pendingSegmentTopIdentifiers :: [Id]
  -- Only a checked module binding can be referenced by another declaration.
  , pendingSegmentOriginalRoot :: Maybe Id
  }

pendingSegmentItems :: PendingTypedSegment -> [TypedItem]
pendingSegmentItems = typedSegmentItems . pendingSegmentValue

-- These genuine checked module tops must survive desugaring's early optimizer
-- until the independently emitted item roots join that same module graph.
pendingSegmentSupportRoots :: PendingTypedSegment -> [Id]
pendingSegmentSupportRoots pending =
  [identifier | identifier <- pendingSegmentTopIdentifiers pending
    , any (elementOfUniqSet identifier . exprFreeVars . snd)
        (mapMaybe typedItemExecutable (pendingSegmentItems pending))]

data TypedItem = TypedItem
  { typedItemPlan :: TypedItemPlan
  -- A pure observation keeps its checked type and ordered position alone.
  , typedItemExecutable :: Maybe (Id, CoreExpr)
  , typedItemInputs :: [TypedItemInput]
  , typedItemActionType :: Type
  , typedItemCaptures :: [TypedCapture]
  , typedItemPredecessor :: Maybe Id
  , typedItemObservation :: Maybe TypedObservation
  }

typedItemRoot :: TypedItem -> Maybe Id
typedItemRoot = fmap fst . typedItemExecutable

data TypedItemInput = TypedItemInput
  { typedInputParameter :: Id
  , typedInputCapture :: Id
  }

data CaptureOrigin = AuthoredLet | ActionOccurrence
  deriving (Eq, Show)

data TypedCapture = TypedCapture
  { typedCaptureIdentifier :: Id
  , typedCaptureOrigin :: CaptureOrigin
  , typedCaptureFixity :: Maybe Fixity
  }

typedCaptureType :: TypedCapture -> Type
typedCaptureType = idType . typedCaptureIdentifier

data ObservationLift = PureObservation | EffectfulObservation
  deriving (Eq, Show)

-- Classification retains the original checked occurrence type without a result capture.
data TypedObservation = TypedObservation
  { typedObservationIdentifier :: Id
  , typedObservationLift :: ObservationLift
  , typedObservationValueType :: Type
  }

typedSegmentRoots :: TypedSegment -> [CoreBind]
typedSegmentRoots segment =
  [NonRec root core | (root,core) <- mapMaybe typedItemExecutable (typedSegmentItems segment)]
  ++ typedSegmentAuxiliaryRoots segment

data TypedSegmentFailure
  = ConflictingDemandName
  | InvalidReservationDigest
  | EmptySegmentPlan
  | InvalidItemOrdinals
  | InvalidItemGenerations
  | InvalidReservedNames
  | InvalidItemCaptures
  | MissingCaptureRoot
  | AmbiguousCaptureRoot
  | UnprovedFixedUnitRoot
  | UnprovedRootAbstraction
  | ModuleDemandParseRejected FilePath String
  | ModuleDemandQuasiQuoteRejected FilePath [String]
  | ModuleDemandImportSourceMismatch
  | InputDemandRenameRejected [Diag]
  | UnprovedRootContinuation
  | UnprovedItemSequence Int
  | MissingLetBinder Int String
  | AmbiguousLetBinder Int String
  | IncompleteLetCapture Int
  | UnprovedOccurrenceProbe Int
  | OccurrenceDoesNotUseStep Int
  | UnprovedItemPayload Int
  | UnprovedItemParameters Int
  | ItemDesugaringFailed Int
  | MissingRenamedCaptures
  | ExistingItemRoot Int
  | UnresolvedItemType Int
  | OpenCaptureType Int [String]
  | OpenItemCore Int [String]
  | CaptureCoreLintFailed [String]
  | UnprovedSegmentOperations
  | UnprovedExpressionOccurrence Int
  | WrongObservationEffectRow Int
  | UnprovedCaptureBinding Int
  | UnprovedSegmentGlobals
  | MissingSegmentPreparation
  | SegmentPlanPurposeMismatch
  deriving (Eq, Show)

instance Exception TypedSegmentFailure
