{-# LANGUAGE DataKinds #-}
{-# LANGUAGE FlexibleContexts #-}
{-# LANGUAGE OverloadedLabels #-}
{-# LANGUAGE OverloadedStrings #-}

-- | Optional coding experiment with conditional review and mailbox advice.
module TurnEvents (annotate, plan, reviewPlan, replay, validLabels) where

import Cartridges (questions)
import qualified Cartridges.Review as Review
import Control.Monad.Freer (Eff, Member)
import Data.Bifunctor (first)
import Data.List (nub)
import Data.Text (Text)
import qualified Data.Text as Text
import qualified Jev.Operators as J
import qualified Jev.Recording as Recording
import Tidepool.Aeson.Value (Value, object, (.=))
import Tidepool.Actors.Exomonad (parentAgent, sendMessage)
import Tidepool.Agent.Contract (CompletedTurn (..))
import Tidepool.Agent.Ref (agentIdentity)
import Tidepool.Agent.Watch (Watches)
import Tidepool.Effects.Core (ActorContext, Commands, Jev, Journal, Notifications, Reflect)
import Tidepool.Journal (trace)
import TurnContext (context, owner)

-- A single unescaped path segment per observation, checked before any call.
validLabels :: [Text] -> Bool
validLabels names = not (null names) && nub names == names && all valid names
  where
    valid name = not (Text.null name) && Text.all allowed name
    allowed c = ('a' <= c && c <= 'z') || ('0' <= c && c <= '9') || c == '_'

type Scores = [(Text, Double)]
type Plan = ([Text], J.Query Scores)

plan :: Value -> Plan
plan input = batch input (questions input)

reviewPlan :: [Review.Topic] -> Value -> Plan
reviewPlan topics input = batch input (concatMap Review.questions topics)

batch :: Value -> [(Text, Text)] -> Plan
batch input selected = (map fst selected, traverse event selected)
  where
    world = J.rawState input
    event (name, prompt) = J.scope name $
      (\answer -> (name, J.yes answer)) <$> J.question world #event (J.noul prompt)

annotate :: (Member Notifications effects, Member ActorContext effects,
             Member Jev effects, Member Journal effects, Member Reflect effects,
             Member Commands effects, Member Watches effects) => CompletedTurn -> Eff effects ()
annotate turn = do
  (input, detail) <- context turn
  (scores, firstPass) <- observe (plan input)
  let followUp = reviewPlan (Review.select scores) detail
      selected = fst followUp
      record stage fields = trace stage (completedTurnId turn) (object (owner turn ++ fields))
  -- Persist the selection before the next effect. A missing review and an
  -- intentional skip must be distinguishable without reimplementing policy.
  record "turn-events" (("review_labels" .= selected) : firstPass)
  case selected of
    [] -> pure ()
    _ -> do
      (answers, review) <- observe followUp
      record "turn-review" review
      case Review.advise (turnDisposition turn) answers of
        Nothing -> pure ()
        Just advice -> do
          let notify target recipient message = do
                sent <- sendMessage recipient message
                record "turn-guidance"
                  [ "advice" .= Text.pack (show advice)
                  , "target" .= (target :: Text)
                  , "admitted" .= either (const False) (const True) sent
                  ]
              remind = notify "self" (turnAgent turn)
          case advice of
            Review.CheckDefinition -> remind
              "Before guessing another variant, check the definition or diagnostic. What would distinguish the next attempt from the last two?"
            Review.TrySlots -> remind
              "If you're paging through source, try browse with one named slot per moving view. Reusing a slot puts away the old page. recall_page can retrieve that exact result. Use separate slots for a comparison."
            Review.SeekDecision -> do
              parent <- parentAgent
              case parent of
                Nothing -> remind
                  "If a decision is blocking you, name the missing choice and what you have ruled out in your report."
                Just supervisor -> notify "parent" supervisor
                  ("Child " <> Text.pack (show (agentIdentity (turnAgent turn)))
                    <> " may be stuck on a decision. Ask which choice it needs and what it has ruled out."
                    <> " Turn " <> completedTurnId turn <> ".")

observe :: Member Jev effects => Plan -> Eff effects (Scores, [(Text, Value)])
observe (labels, query) =
  if not (validLabels labels) then error "Expected unique snake_case cartridge labels"
    else do
      observed <- J.runQuery query
      let failure = either (Just . Text.take 512 . Text.pack . show) (const Nothing) (J.result observed)
          archive = Recording.recordingArchive (J.recordings observed)
      pure (either (const []) id (J.result observed),
        [ "version" .= (2 :: Int)
        , "labels" .= labels
        , "failure" .= failure
        , "archive" .= Recording.archiveValue archive
        ])

-- Supply the bounded state from records[0].request.state and the whole archive.
-- Jev checks the exact request, including the current question definitions.
replay :: Plan -> Value -> Either Text Scores
replay (_, query) archive = do
  recorded <- first (Text.pack . show) (Recording.archiveFromValue archive)
  ready <- first (Text.pack . show) (J.prepareQuery J.jevLatest query)
  first (Text.pack . show) (J.result (J.replayQuery ready (Recording.archiveRecords recorded)))
