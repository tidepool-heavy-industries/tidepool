{-# LANGUAGE FlexibleContexts #-}
{-# LANGUAGE OverloadedStrings #-}

module Cartridges.Advice (after, eligible) where

import Control.Monad.Freer (Eff, Member)
import qualified Data.Text as Text
import Project.Watchdog (Heuristic (..), Outcome (Advise), watchWith)
import Tidepool.Aeson.FromJSON (Result (..), fromJSON)
import Tidepool.Agent.Contract
import qualified Tidepool.Command.Tools as Command
import Tidepool.Effects.Core (ActorContext, Jev, Notifications, Reflect)

-- Spend an extra judgment on inline scripts. A single-line command can
-- also edit a file, but this is a budget choice, not a classification.
-- A clean shell exit can still leave a test exercising the wrong boundary.
-- Never let a rendered success message stand in for command facts.
eligible :: ToolCall -> ToolResult -> Bool
eligible call result
  | toolCallName call == "bash", toolResultName result == "bash"
  , Success Command.Execute {Command.cmd = script} <- fromJSON (toolCallArguments call)
  , Text.any (== '\n') (Text.strip script)
  , Success Command.ObservedCommand
      { Command.state = Command.Finished
      , Command.successful = Just True
      , Command.outcome = Just (Command.OutcomeExited 0)
      , Command.cleanup = Just Command.CleanupClean
      , Command.complete = True
      } <- fromJSON (toolResultValue result) = True
  | otherwise = False

after :: (Member Jev effects, Member ActorContext effects, Member Notifications effects,
          Member Reflect effects)
      => Maybe (ToolCall -> ToolResult -> Eff effects Annotation)
      -> ToolCall -> ToolResult -> Eff effects Annotation
after base call result = do
  original <- maybe (pure NoAnnotation) (\hook -> hook call result) base
  case original of
    NoAnnotation | eligible call result -> watchWith advice call result
    _ -> pure original

advice :: [Heuristic]
advice =
  [ Heuristic "fixture_bypass"
      "Does this edit repeat raw Git setup in tests to work around a fixture helper's path type, when the visible helper can express the same operations with a filesystem path? Require both the duplicate setup and evidence of the helper."
      0.8 (Advise "Check ScriptedWriter before repeating Git setup. Its file helpers accept filesystem paths, including non-UTF-8 names.")
  , Heuristic "identity_collision"
      "Is this command writing a regression test for a path spelling or encoding bug that checks only whether a lookup succeeds, even though a different valid resource can be selected? Require an actual test edit and a concrete ambiguity. Exclude reads and tests already asserting exact identities."
      0.8 (Advise "Try a valid decoy at the ambiguous name and assert which resource the consumer selected. A successful lookup alone can hide the bug.")
  , Heuristic "fixture_gap"
      "Does this command create or run a test that fabricates a producer's output in a format that conflicts with visible evidence of what that producer emits? Require the concrete discrepancy. Reading source or mentioning a fixture is insufficient."
      0.8 (Advise "Check the fixture against the real producer. Capture its output for the same input and exercise the consumer with those bytes.")
  ]
