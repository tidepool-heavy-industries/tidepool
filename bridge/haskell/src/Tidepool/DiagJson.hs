{-# LANGUAGE TypeFamilies #-}

-- | Fixed-shape JSON diagnostics report emitted on stdout by
-- @tidepool-extract-bin@ for EVERY invocation (success or failure) — see
-- @app/Main.hs@. Hand-rolled serializer (no @aeson@ dependency): the shape is
-- small and fixed, so a dependency buys nothing here.
module Tidepool.DiagJson
  ( ReportOutcome(..)
  , DiagSeverity(..)
  , Diag(..)
  , SourceRejection(..), InputRejection(..), DependencyLoadFailure(..)
  , diagsFromSourceError, diagsFromMessages
  , dependencyDiagnostic
  , diagFromException
  , renderDiagsJson
  , renderInspectionDiagnostics
  , renderDiag
  , spanOf
  ) where

import Control.Exception (Exception, SomeException)
import Tidepool.ExecutionSource (ExecutionSourceFailure)
import Data.Foldable (toList)
import Data.List (intercalate, nub)
import qualified Data.List.NonEmpty as NE

import GHC (SrcSpan(..), srcSpanFile, srcSpanStartLine, srcSpanStartCol, srcSpanEndLine, srcSpanEndCol)
import GHC.Types.Error
  ( MsgEnvelope(..), Severity(..), Diagnostic(..), UnknownDiagnostic
  , mkUnknownDiagnostic, mkSimpleDecorated, getMessages, Messages, NoDiagnosticOpts(..) )
import GHC.Types.SourceError (SourceError, srcErrorMessages)
import GHC.Driver.Errors.Types (GhcMessage(..), GhcMessageOpts(..), DriverMessageOpts(..))
import GHC.Tc.Errors.Types (TcRnMessage(..), TcRnMessageDetailed(..), TcRnMessageOpts(..))
import GHC.Iface.Errors.Types (IfaceMessageOpts(..), BuildingCabalPackage(..))
import GHC.Types.Name (nameModule_maybe, nameOccName)
import GHC.Types.Name.Occurrence (occNameString)
import GHC.Types.Name.Reader (GlobalRdrElt, gre_name)
import GHC.Unit.Module (moduleName, moduleNameString)
import GHC.Utils.Error (formatBulleted)
import GHC.Utils.Outputable (renderWithContext, defaultSDocContext, SDocContext(..), mkErrStyle, text, ($$))
import GHC.Data.FastString (unpackFS)
import Tidepool.Json (jsonString)

-- | The result of one accepted compiler-worker request.
data ReportOutcome
  = ReportSuccess
  | ReportInputRejected
  | ReportSourceFailure
  | ReportWorkerFailure

-- Compiler-request authority errors occur before GHC source checking.
data InputRejection
  = InvalidWorkerRequest String
  | SearchInputsChanged
  | CheckedPurposeMismatch
  | InvalidCheckingWrapper String
  | InvalidDeclarationReservation
  | InvalidDeclarationWrapper String
  | InvalidCellPlanRequest
  | OriginalSourceSelectionRejected ExecutionSourceFailure
  | OriginalSourceSelectionInputUnavailable String
  deriving Show
instance Exception InputRejection

-- | A source rejection during compiler checking or extraction.
-- Distinct from unexpected worker exceptions; the report keeps that distinction.
data SourceRejection = SourceRejection String | SourceDiagnostics [Diag] deriving Show
instance Exception SourceRejection

-- GHC's dependency loader can return Failed after reporting diagnostics only
-- through its logger. Retain the source failure separately from a loader that
-- failed without any source diagnostics.
data DependencyLoadFailure
  = DependencySourceFailure [Diag]
  | DependencyWorkerFailure
  deriving Show
instance Exception DependencyLoadFailure

-- | Severity carried by one structured diagnostic.
data DiagSeverity = DiagError | DiagWarning deriving (Eq, Show)

-- | One diagnostic: an optional source span, a severity ("error"/"warning"),
-- and the rendered message text.
data Diag = Diag
  { dFile     :: Maybe (String, Int, Int, Int, Int)
  -- ^ @(file, startLine, startCol, endLine, endCol)@; 'Nothing' when GHC has
  -- no real span for the diagnostic ('UnhelpfulSpan').
  , dSeverity :: DiagSeverity
  , dMessage  :: String
  } deriving (Eq, Show)

renderInspectionDiagnostics :: [Diag] -> String
renderInspectionDiagnostics = intercalate "\n" . map render
  where
    render diagnostic = location diagnostic ++ dMessage diagnostic
    location diagnostic = case dFile diagnostic of
      Just (file, line, column, _, _) -> file ++ ":" ++ show line ++ ":" ++ show column ++ ": "
      Nothing -> ""

-- | Every diagnostic (errors + warnings) carried by a caught 'SourceError',
-- in the order GHC collected them.
diagsFromSourceError :: SourceError -> [Diag]
diagsFromSourceError = diagsFromMessages . srcErrorMessages

-- Demand renaming and ordinary compilation preserve the same GHC envelopes.
diagsFromMessages :: Messages GhcMessage -> [Diag]
diagsFromMessages = map envelopeToDiag . toList . getMessages

envelopeToDiag :: MsgEnvelope GhcMessage -> Diag
envelopeToDiag env = Diag
  { dFile     = spanOf (errMsgSpan env)
  , dSeverity = severityOf (errMsgSeverity env)
  , dMessage  = rendered ++ maybe "" ("\n" ++) (ambiguousOccurrenceHint (errMsgDiagnostic env))
  }
  where
    ctx = defaultSDocContext { sdocStyle = mkErrStyle (errMsgContext env) }
    rendered = renderWithContext ctx
                 (formatBulleted (diagnosticMessage diagOpts (errMsgDiagnostic env)))

-- GHC's load barrier renders diagnostics before invoking LogAction. Add the
-- same typed source hint before that erasure so DependencySourceFailure retains
-- it, while leaving GHC's diagnostic options, reason, code and hints intact.
dependencyDiagnostic :: GhcMessage -> UnknownDiagnostic GhcMessageOpts
dependencyDiagnostic = mkUnknownDiagnostic . HintedDiagnostic

newtype HintedDiagnostic = HintedDiagnostic GhcMessage

instance Diagnostic HintedDiagnostic where
  type DiagnosticOpts HintedDiagnostic = GhcMessageOpts
  diagnosticMessage options (HintedDiagnostic message) =
    case ambiguousOccurrenceHint message of
      Nothing -> diagnosticMessage options message
      Just hint -> mkSimpleDecorated
        (formatBulleted (diagnosticMessage options message) $$ text hint)
  diagnosticReason (HintedDiagnostic message) = diagnosticReason message
  diagnosticHints (HintedDiagnostic message) = diagnosticHints message
  diagnosticCode (HintedDiagnostic message) = diagnosticCode message

-- | GHC's own "Ambiguous occurrence" rendering already names each candidate
-- ("either 'A.candidateSummary' ... or 'B.candidateSummary' ...") but never
-- says what to do about it. This appends one line naming every candidate in
-- copyable, fully-qualified form and the two fixes: qualify the use, or hide
-- one of the imports. Unwraps the same 'TcRnMessageWithInfo'/
-- 'TcRnWithHsDocContext' context wrappers 'rejectedCellInstances' in
-- "Tidepool.GhcPipeline" already unwraps for other 'TcRnMessage' matches.
ambiguousOccurrenceHint :: GhcMessage -> Maybe String
ambiguousOccurrenceHint (GhcTcRnMessage message) = go message
  where
    go (TcRnMessageWithInfo _ (TcRnMessageDetailed _ inner)) = go inner
    go (TcRnWithHsDocContext _ inner) = go inner
    go (TcRnAmbiguousName _ _ candidates) = Just $
      "qualify the use (" ++ intercalate " or " (map quoted qualifiedNames)
        ++ ") or hide one import"
      where
        qualifiedNames = nub (map qualifiedCandidateName (NE.toList candidates))
        quoted name = "`" ++ name ++ "`"
    go _ = Nothing
ambiguousOccurrenceHint _ = Nothing

qualifiedCandidateName :: GlobalRdrElt -> String
qualifiedCandidateName gre = case nameModule_maybe name of
  Just m -> moduleNameString (moduleName m) ++ "." ++ occNameString (nameOccName name)
  Nothing -> occNameString (nameOccName name)
  where
    name = gre_name gre

-- | The rendering options a caught diagnostic is formatted with. GHC's own
-- 'GHC.Types.Error.defaultDiagnosticOpts' hardcodes @tcOptsShowContext =
-- True@ — using it here would silently ignore 'canonicalizeDFlags''s
-- unconditional @gopt_unset Opt_ShowErrorContext@ and re-admit the
-- \"In the expression: …\" / \"In an equation for `__b'\" context trails
-- that flag exists to drop. The live session's real 'DynFlags' aren't
-- reachable here (the catch happens in @app/Main.hs@, after 'runGhc' has
-- already exited), but 'canonicalizeDFlags' applies unconditionally in every
-- pipeline path — 'Opt_ShowErrorContext' is never session-dependent — so
-- mirroring its always-off value directly is a faithful implementation of
-- the same policy, not a value derived from a stale or guessed session.
diagOpts :: GhcMessageOpts
diagOpts = GhcMessageOpts
  { psMessageOpts     = NoDiagnosticOpts
  , tcMessageOpts     = TcRnMessageOpts
      { tcOptsShowContext = False
      , tcOptsIfaceOpts   = ifaceOpts
      }
  , dsMessageOpts     = NoDiagnosticOpts
  , driverMessageOpts = DriverMessageOpts
      { psDiagnosticOpts    = NoDiagnosticOpts
      , ifaceDiagnosticOpts = ifaceOpts
      }
  }
  where
    ifaceOpts = IfaceMessageOpts
      { ifaceShowTriedFiles       = False
      , ifaceBuildingCabalPackage = NoBuildingCabalPackage
      }

spanOf :: SrcSpan -> Maybe (String, Int, Int, Int, Int)
spanOf (RealSrcSpan rss _) =
  Just (unpackFS (srcSpanFile rss), srcSpanStartLine rss, srcSpanStartCol rss, srcSpanEndLine rss, srcSpanEndCol rss)
spanOf (UnhelpfulSpan _) = Nothing

severityOf :: Severity -> DiagSeverity
severityOf SevError   = DiagError
severityOf SevWarning = DiagWarning
severityOf SevIgnore  = DiagWarning

-- | A non-'SourceError' exception (parse failure before a GHC diagnostic
-- session exists, an @error@ call, IO failure, ...): no real span, always
-- severity @"error"@, message is @show@ of the exception.
diagFromException :: SomeException -> Diag
diagFromException e = Diag { dFile = Nothing, dSeverity = DiagError, dMessage = show e }

-- | Render the fixed-shape report:
-- @{"version":2,"outcome":"...","diagnostics":[{"span":{...}|null,"severity":"...","message":"..."}]}@
renderDiagsJson :: ReportOutcome -> [Diag] -> String
renderDiagsJson outcome diags =
  "{\"version\":2,\"outcome\":" ++ jsonString (renderOutcome outcome)
    ++ ",\"diagnostics\":[" ++ intercalate "," (map renderDiag diags) ++ "]}"

renderOutcome :: ReportOutcome -> String
renderOutcome ReportSuccess       = "success"
renderOutcome ReportInputRejected = "input-rejected"
renderOutcome ReportSourceFailure = "source-failure"
renderOutcome ReportWorkerFailure = "worker-failure"

renderSeverity :: DiagSeverity -> String
renderSeverity DiagError   = "error"
renderSeverity DiagWarning = "warning"

renderDiag :: Diag -> String
renderDiag (Diag mspan sev msg) =
  "{\"span\":" ++ renderSpan mspan
    ++ ",\"severity\":" ++ jsonString (renderSeverity sev)
    ++ ",\"message\":" ++ jsonString msg ++ "}"

renderSpan :: Maybe (String, Int, Int, Int, Int) -> String
renderSpan Nothing = "null"
renderSpan (Just (file, sl, sc, el, ec)) =
  "{\"file\":" ++ jsonString file
    ++ ",\"startLine\":" ++ show sl
    ++ ",\"startCol\":" ++ show sc
    ++ ",\"endLine\":" ++ show el
    ++ ",\"endCol\":" ++ show ec ++ "}"
