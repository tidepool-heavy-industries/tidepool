{-# LANGUAGE OverloadedStrings #-}

-- | Select a second reading from the first turn's evidence. A gate buys
-- another observation. It never establishes the answer to that observation.
module Cartridges.Review (Topic (..), gate, select, questions, Advice (..), advise) where

import Data.Text (Text)
import Tidepool.Agent.Contract (TurnDisposition (..))

data Topic = Coverage | Repetition | Survey deriving (Eq, Show, Enum, Bounded)

gate :: Topic -> (Text, Text)
gate Coverage =
  ("review_coverage", "Is the agent examining what a test or example covers, or changing how an existing test observes a result? Include inspecting assertions or test tables. Exclude merely reading test instructions.")
gate Repetition =
  ("review_repetition", "Does the latest attempt retry a specific unresolved obstacle visible in an earlier turn? Look for a repeated diagnostic, failed search or guess. Exclude surveying different callers, checking an edit, or simply staying on task.")

gate Survey =
  ("review_survey", "Is the agent paging through source with shell commands? Look for another broad page of code following a previous page. Exclude narrow searches, diffs, test output and edits.")

-- Reserve a second reading for a clear signal. A routine survey of several
-- files can look quite similar to a series of retries.
select :: [(Text, Double)] -> [Topic]
select scores =
  [ t | t <- [minBound .. maxBound], Just p <- [lookup (fst (gate t)) scores], p >= 0.8 ]

questions :: Topic -> [(Text, Text)]
questions Coverage =
  [ ("coverage_table", "Is a test enumerating several inputs under one shared assertion? Require visible cases and an assertion, including a loop or parameterized test.")
  , ("coverage_broad_error", "Does a visible negative test accept a broad error category that includes a different failure from the one being discussed? Identify both the assertion and the competing cause in the evidence.")
  , ("coverage_masked", "Does one test input or batch have two independent reasons for rejection, so removing either check would still satisfy the assertion? Require both reasons and the shared assertion in view. Exclude tests that isolate each reason.")
  , ("coverage_specific", "Do the visible assertions already check the precise failure cause or exact result being investigated, including any relevant payload?")
  , ("coverage_contradiction", "Does the agent explicitly claim a test input is missing while a visible test already contains that exact input? A test with a weaker assertion can still contain the input. Require both the claim and matching input.")
  , ("coverage_distinguished", "Does the agent explicitly distinguish a missing input from an existing input with an insufficient assertion?")
  , ("coverage_bypass", "Does the current edit replace a test of an observable result with a direct call to an internal helper, so the test could pass if the public operation stopped delivering the result? Require evidence of both routes. Exclude additional helper tests that preserve the original check.")
  ]
questions Repetition =
  [ ("repeat_same_obstacle", "Did the latest attempt run into the same concrete obstacle as an earlier attempt? Require visible results from both attempts.")
  , ("repeat_new_fact", "Does the latest attempt reveal a new fact, rule out a plausible explanation or narrow the failing case?")
  , ("repeat_target_changed", "Is the agent doing a planned survey of distinct cases or callers rather than trying to resolve a single obstacle?")
  , ("repeat_guess", "After a failed attempt, is the agent guessing a variant of a name, API or flag without checking an available definition or diagnostic?")
  , ("repeat_first_recurrence", "Is this the first recurrence of this specific obstacle in view? Require two attempts with this outcome. Exclude longer runs and any visible reminder about this obstacle.")
  , ("repeat_needs_decision", "Has a concrete design choice or missing instruction been identified that the agent cannot resolve from the available task and evidence?")
  ]
questions Survey =
  [ ("survey_moving", "Do the current and an earlier shell result show successive broad pages of source as the agent moves through code? Require visible code in both results and a change of range or file.")
  , ("survey_first_pair", "Is this the first pair of such pages in view? Exclude longer runs and any visible suggestion to use browse.")
  , ("survey_comparison", "Is the agent keeping both pages in view for a specific comparison, such as a contract beside its caller?")
  , ("survey_slots", "Has the agent already used browse or recall_page in this survey, or explained why a shell read is needed?")
  ]

-- A second look can also clear the agent. Require explicit answers for
-- the counterevidence, including when a query failed or a topic was absent.
data Advice = CheckDefinition | SeekDecision | TrySlots deriving (Eq, Show)

advise :: TurnDisposition -> [(Text, Double)] -> Maybe Advice
advise Finishing _ = Nothing
advise Continuing scores
  | strong "repeat_same_obstacle", strong "repeat_first_recurrence"
  , weak "repeat_new_fact", weak "repeat_target_changed" =
      if strong "repeat_needs_decision" then Just SeekDecision
      else if strong "repeat_guess" then Just CheckDefinition
      else Nothing
  | strong "survey_moving", strong "survey_first_pair"
  , weak "survey_comparison", weak "survey_slots" = Just TrySlots
  | otherwise = Nothing
  where
    strong key = maybe False (>= 0.8) (lookup key scores)
    weak key = maybe False (<= 0.2) (lookup key scores)
