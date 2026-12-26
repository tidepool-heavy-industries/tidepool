{-# LANGUAGE FlexibleContexts #-}
{-# LANGUAGE OverloadedStrings #-}

module TurnContext (context, owner, history, activity) where

import Control.Monad.Freer (Eff, Member)
import qualified Data.Map.Strict as Map
import Data.Text (Text)
import qualified Data.Text as T
import Tidepool.Aeson.Value (Value (..), eitherDecodeValue, object, (.=))
import Tidepool.Agent.Contract (CompletedTurn (..), TurnDisposition (..))
import Tidepool.Agent.Ref (agentIdentity)
import Tidepool.Agent.Watch (Watches)
import qualified Tidepool.Command as Cmd
import Tidepool.Effects.Core
  ( Commands, ConversationRole (..), ConversationTurn (..), ConversationTurnState (..)
  , Reflect, ReflectError (..), TurnItem (..), reflect )

-- Keep both the operation and its trailing assertion or diagnostic.
excerpt :: Int -> Text -> Value
excerpt limit body = object ["text" .= portion, "truncated" .= clipped]
  where
    clipped = not (T.null (T.drop limit body))
    half = limit `div` 2
    portion | clipped = T.take half body <> "\n…\n" <> T.takeEnd half body
            | otherwise = body

newtype CallId = CallId { callIdText :: Text }
  deriving (Eq)

-- Long call ids are omitted from presentation while matching keeps the full id.
presentCallId :: CallId -> Maybe Text
presentCallId (CallId text)
  | T.length text <= 160 = Just text
  | otherwise = Nothing

-- Native receipts can spend most of the excerpt on operation metadata.
-- Prefer the already presented output, falling back to ordinary tool text.
presented :: CallId -> Text -> Text
presented key body = case eitherDecodeValue body of
  Right (Object fields)
    | Just (Object result) <- receipt fields
    , Just (Array items) <- Map.lookup "items" result
    , outputs@(_:_) <- [text | Object item <- items, Just (String text) <- [Map.lookup "output" item], not (T.null text)]
      -> T.intercalate "\n" outputs
  _ -> body
  where
    -- afterTurn has canonical receipts. Reflected history has the
    -- corresponding model presentation, or plain text after an edit.
    receipt fields
      | Just (Object native) <- Map.lookup "nativeResult" fields =
          Map.lookup "body" native
      | Just (Object ref) <- Map.lookup "resultRef" fields
      , Map.lookup "resultCall" ref == Just (String (callIdText key)) = Just (Object fields)
      | otherwise = Nothing

-- Responses list all calls before their results. Pair before clipping, within
-- this request only. A completed provider response can still lack a result.
activity :: Int -> Int -> [TurnItem] -> Value
activity count size items = object
  [ "assistant" .= excerpt size (T.intercalate "\n" [t | TurnMessage RoleAssistant t <- items])
  , "calls" .= take count calls
  , "more_calls" .= not (null (drop count calls))
  ]
  where
    calls = [object
      [ "call" .= presentCallId key
      , "tool" .= T.take 120 name
      , "arguments" .= excerpt size args
      , "result" .= case [out | TurnToolResult k out <- items, CallId k == key] of
          [out] -> Just (excerpt size (presented key out))
          _ -> Nothing
      ] | TurnToolCall rawKey name args <- items, let key = CallId rawKey]

-- Only the prefix preceding the issued id is prior context. A shifted head
-- without that anchor cannot establish which observations came first.
history :: Int -> Text -> Either ReflectError [ConversationTurn] -> (Text, [Value], [Value])
history _ _ (Left ReflectUnbound) = ("unbound", [], [])
history _ _ (Left (ReflectUnreadable _)) = ("unreadable", [], [])
history size key (Right turns) = case break ((== key) . turnIdentity) turns of
  (_, []) -> ("anchor_missing", [], [])
  (prior, current:_) ->
    ( "recent"
    , [object ["request" .= turnIdentity t, "activity" .= activity 2 size (turnItems t)]
      | t <- latest 6 [p | p <- prior, TurnCompleted _ <- [turnState p]]]
    , latest 2
        [excerpt 2400 text | t <- prior ++ [current], TurnMessage RoleUser text <- turnItems t]
    )

  where
    latest n = reverse . take n . reverse

-- This project observes tracked edits in the disposable task checkout.
-- Exclude the harness itself. A failed or incompletely captured diff is unknown.
context :: (Member Reflect effects, Member Commands effects, Member Watches effects)
        => CompletedTurn -> Eff effects (Value, Value)
context turn = do
  -- Cover a typical 25-round task plus interruptions. Only the latest six
  -- completed responses and two instructions go into the query.
  recent <- reflect 32
  diff <- Cmd.quiet $ Cmd.run $ Cmd.argv
    ["git", "diff", "--no-ext-diff", "--no-textconv", "--no-color", "-U1", "HEAD",
     "--", ".", ":(exclude).exomonad"]
  let view size currentSize =
        let (availability, previous, instructions) = history size (completedTurnId turn) recent
        in object $ owner turn ++
          [ "request" .= completedTurnId turn
          , "instructions" .= instructions, "history" .= availability, "previous" .= previous
          , "current" .= activity 4 currentSize (completedItems turn)
          , "changes" .= either (const Nothing) (Just . excerpt 4800) (Cmd.stdout diff)
          ]
  -- Both views share the exact same snapshot. The wider excerpts are
  -- demanded only when the first observation opens a review.
  pure (view 320 1200, view 1400 3600)

-- Use the same identity for the Jev request and the Journal envelope.
owner :: CompletedTurn -> [(Text, Value)]
owner turn =
  [ "actor" .= actor, "incarnation" .= incarnation
  , "disposition" .= disposition (turnDisposition turn)
  ]
  where
    (actor, incarnation) = agentIdentity (turnAgent turn)
    disposition Continuing = "continuing" :: Text
    disposition Finishing = "finishing"
