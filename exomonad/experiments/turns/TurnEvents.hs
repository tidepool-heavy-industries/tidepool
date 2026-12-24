{-# LANGUAGE DataKinds #-}
{-# LANGUAGE FlexibleContexts #-}
{-# LANGUAGE OverloadedLabels #-}
{-# LANGUAGE OverloadedStrings #-}

-- | Optional coding experiment. The only outputs are Jev observations and a
-- trace entry. The actor receives no messages, guidance or new tools.
module TurnEvents (annotate, plan, replay, validLabels) where

import Cartridges (questions)
import Control.Monad.Freer (Eff, Member)
import Data.Bifunctor (first)
import Data.List (nub)
import Data.Text (Text)
import qualified Data.Text as Text
import qualified Jev.Operators as J
import qualified Jev.Recording as Recording
import Tidepool.Aeson.Value (Value, object, (.=))
import Tidepool.Agent.Contract (CompletedTurn (..))
import Tidepool.Agent.Watch (Watches)
import Tidepool.Effects.Core (Commands, Jev, Journal, Reflect)
import Tidepool.Journal (trace)
import TurnContext (context, owner)

-- A single unescaped path segment per observation, checked before any call.
validLabels :: [Text] -> Bool
validLabels names = not (null names) && nub names == names && all valid names
  where
    valid name = not (Text.null name) && Text.all allowed name
    allowed c = ('a' <= c && c <= 'z') || ('0' <= c && c <= '9') || c == '_'

-- The expected labels and the query always come from the same selection.
plan :: Value -> ([Text], J.Query Value)
plan input = (map fst selected, object <$> traverse event selected)
  where
    selected = questions input
    world = J.rawState input
    event (name, prompt) = J.scope name $
      (\answer -> name .= J.yes answer) <$> J.question world #event (J.noul prompt)

annotate :: (Member Jev effects, Member Journal effects, Member Reflect effects,
             Member Commands effects, Member Watches effects) => CompletedTurn -> Eff effects ()
annotate turn = do
  input <- context turn
  let (labels, query) = plan input
  if not (validLabels labels) then error "Expected unique snake_case cartridge labels"
    else do
      observed <- J.runQuery query
      let failure = either (Just . Text.take 512 . Text.pack . show) (const Nothing) (J.result observed)
          archive = Recording.recordingArchive (J.recordings observed)
      trace "turn-events" (completedTurnId turn) $ object $ owner turn ++
        [ "version" .= (2 :: Int)
        , "labels" .= labels
        , "failure" .= failure
        , "archive" .= Recording.archiveValue archive
        ]

-- Supply the bounded state from records[0].request.state and the whole archive.
-- Jev checks the exact request, including the current question definitions.
replay :: Value -> Value -> Either Text Value
replay input archive = do
  recorded <- first (Text.pack . show) (Recording.archiveFromValue archive)
  ready <- first (Text.pack . show) (J.prepareQuery J.jevLatest (snd (plan input)))
  first (Text.pack . show) (J.result (J.replayQuery ready (Recording.archiveRecords recorded)))
