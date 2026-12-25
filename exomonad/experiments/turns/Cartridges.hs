{-# LANGUAGE OverloadedStrings #-}

-- | Choose the project's questions here before starting a task.
module Cartridges (questions) where

import qualified Cartridges.Engineering as Engineering
import qualified Cartridges.Exomonad as Exomonad
import qualified Cartridges.Review as Review
import qualified Cartridges.Tidepool as Tidepool
import qualified Data.Map.Strict as Map
import Data.Text (Text)
import qualified Data.Text as T
import Tidepool.Aeson.Value (Value (..))

-- Select from the recorded state so replay makes the same decision.
-- A turn without a report cannot contain a false completion claim.
questions :: Value -> [(Text, Text)]
questions input = concat
  [ [Review.gate Review.Coverage, Review.gate Review.Repetition]
  , [Review.gate Review.Survey | any shellRead calls, any shellRead recentCalls]
  , named "engineering" Engineering.questions
  , named "engineering" [q | hasInstructions, q <- Engineering.assignment]
  , named "engineering" [q | hasText ["current", "assistant", "text"], q <- Engineering.reports]
  , named "tidepool" [q | hasText ["changes", "text"], q <- Tidepool.questions]
  , named "engineering" [q | not (null calls), q <- Engineering.checks]
  , named "engineering" [q | hasResults, q <- Engineering.results]
  , named "exomonad" [q | not (null calls), q <- Exomonad.calls]
  , named "exomonad" [q | any pageRead (calls ++ recentCalls), q <- Exomonad.pages]
  , named "exomonad" [q | hasResults, q <- Exomonad.results]
  , named "exomonad" [q | any invoked ["haskell", "haskell_sync"], q <- Exomonad.notebook]
  , named "exomonad" [q | any invoked ["bash", "write_stdin", "read_output", "cancel_command"], q <- Exomonad.commands]
  ]
  where
    named family = map (\(key, prompt) -> (family <> "_" <> key, prompt))
    calls = case field ["current", "calls"] input of
      Just (Array xs) -> xs
      _ -> []
    recentCalls = case field ["previous"] input of
      Just (Array turns) -> [call | t <- turns, Just (Array xs) <- [field ["activity", "calls"] t], call <- xs]
      _ -> []
    pageRead call = field ["tool"] call `elem` [Just (String "browse"), Just (String "recall_page")]
    invoked tool = any ((== Just (String tool)) . field ["tool"]) calls
    hasResult = maybe False (/= Null) . field ["result"]
    shellRead call = field ["tool"] call == Just (String "bash") && hasResult call
    hasResults = any hasResult calls
    hasInstructions = case field ["instructions"] input of
      Just (Array (_:_)) -> True
      _ -> False
    hasText path = case field path input of
      Just (String t) -> not (T.null (T.strip t))
      _ -> False
    field [] value = Just value
    field (key:keys) (Object fields) = Map.lookup key fields >>= field keys
    field _ _ = Nothing
