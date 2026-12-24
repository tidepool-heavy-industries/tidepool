{-# LANGUAGE DataKinds #-}
{-# LANGUAGE FlexibleContexts #-}
{-# LANGUAGE OverloadedLabels #-}
{-# LANGUAGE OverloadedStrings #-}

-- | Optional coding experiment. The only outputs are Jev observations and a
-- trace entry. The actor receives no messages, guidance or new tools.
module TurnEvents (annotate, query, replay) where

import Control.Monad.Freer (Eff, Member)
import Data.Bifunctor (first)
import Data.Maybe (mapMaybe)
import Data.Text (Text)
import qualified Data.Text as Text
import qualified Jev.Operators as J
import qualified Jev.Recording as Recording
import Tidepool.Aeson.Value (Value, object, (.=))
import Tidepool.Agent.Contract (CompletedTurn (..), TurnDisposition (..))
import Tidepool.Agent.Ref (agentIdentity)
import Tidepool.Effects.Core (ConversationRole (..), Jev, Journal, TurnItem (..))
import Tidepool.Journal (trace)

-- One shared state lets Jev group all independent questions in a single call.
-- Each label names both the recorded occurrence and its unthresholded score.
query :: Value -> J.Query Value
query input = object <$> traverse event
  [ ("discovery", "Did the agent uncover a concrete fact about the code or environment?")
  , ("revision", "Did the agent revise an earlier assumption or approach in light of evidence?")
  , ("verification", "Does this turn contain a tool call running a test or check of the work? An assistant summary of prior tests does not count.")
  , ("check_failure", "Does a tool result here show a failed check, assertion or traceback, even if the overall shell command exited successfully?")
  , ("retry", "Is there evidence of another attempt at an operation that failed earlier?")
  , ("confusion", "Did the agent express uncertainty about how to proceed or use an interface?")
  , ("missing_capability", "Did the agent encounter an unavailable capability it needed?")
  , ("composition", "Did the agent combine existing operations into a reusable workflow?")
  , ("delegation", "Did the agent hand a concrete task to another agent?")
  , ("completion_claim", "Does an assistant message explicitly claim completion of the task? A file edit or test result alone is insufficient.")
  ]
  where
    world = J.rawState input
    event (name, prompt) = J.scope name $
      (\answer -> name .= J.yes answer) <$> J.question world #event (J.noul prompt)

-- Budget for four call/result pairs or the equivalent mix of assistant text
-- and tool activity. Keep excerpts in their original order. A missing call
-- identity is safer than joining two different calls on a truncated prefix.
evidence :: CompletedTurn -> Value
evidence turn = object
  [ "items" .= take 8 items
  , "more_items" .= not (null (drop 8 items))
  ]
  where
    items = mapMaybe excerpt (completedItems turn)
    excerpt (TurnMessage RoleAssistant body) = Just (item "assistant" body [])
    excerpt (TurnMessage _ _) = Nothing
    excerpt (TurnToolCall identity name arguments) = Just $
      item "arguments" arguments ["call" .= call identity, "tool" .= Text.take 120 name]
    excerpt (TurnToolResult identity output) = Just $
      item "result" output ["call" .= call identity]
    -- Verification often follows a long edit in the same shell invocation.
    clipped "arguments" body True = Text.take 800 body <> "\n…\n" <> Text.takeEnd 397 body
    clipped _ body _ = Text.take 1200 body
    call identity
      | Text.null (Text.drop 160 identity) = Just identity
      | otherwise = Nothing
    item key body fields =
      let truncated = not (Text.null (Text.drop 1200 body))
      in object (key .= clipped key body truncated : "truncated" .= truncated : fields)

annotate :: (Member Jev effects, Member Journal effects) => CompletedTurn -> Eff effects ()
annotate turn = do
  observed <- J.runQuery (query (evidence turn))
  let (actor, incarnation) = agentIdentity (turnAgent turn)
      disposition = case turnDisposition turn of
        Continuing -> "continuing" :: Text
        Finishing -> "finishing"
      result = J.result observed
  trace "turn-events" (completedTurnId turn) $ object
    [ "version" .= (1 :: Int)
    , "actor" .= actor
    , "incarnation" .= incarnation
    , "disposition" .= disposition
    , "scores" .= either (const Nothing) Just result
    , "failure" .= either (Just . Text.take 512 . Text.pack . show) (const Nothing) result
    , "archive" .= Recording.archiveValue (Recording.recordingArchive (J.recordings observed))
    ]

-- Supply the bounded state from records[0].request.state and the whole archive.
-- Jev checks the exact request, including the current question definitions.
replay :: Value -> Value -> Either Text Value
replay input archive = do
  recorded <- first (Text.pack . show) (Recording.archiveFromValue archive)
  ready <- first (Text.pack . show) (J.prepareQuery J.jevLatest (query input))
  first (Text.pack . show) (J.result (J.replayQuery ready (Recording.archiveRecords recorded)))
