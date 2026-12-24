{-# LANGUAGE OverloadedStrings #-}

-- | Select a second reading from the first turn's evidence. A gate buys
-- another observation. It never establishes the answer to that observation.
module Cartridges.Review (Topic (..), gates, select, questions, Advice (..), advise) where

import Data.Text (Text)
import Tidepool.Agent.Contract (TurnDisposition (..))

data Topic = Coverage | Repetition deriving (Eq, Show)

gate :: Topic -> (Text, Text)
gate Coverage =
  ("review_coverage", "Is the agent currently examining existing tests or examples to decide what behavior is covered, missing, or worth adding? Include inspecting assertions or test tables. Exclude merely reading test instructions.")
gate Repetition =
  ("review_repetition", "Does the latest attempt retry a specific unresolved obstacle visible in an earlier turn? Look for a repeated diagnostic, failed search or guess. Exclude surveying different callers, checking an edit, or simply staying on task.")

topics :: [Topic]
topics = [Coverage, Repetition]

gates :: [(Text, Text)]
gates = map gate topics

-- Reserve a second reading for a clear signal. A routine survey of several
-- files can look quite similar to a series of retries.
select :: [(Text, Double)] -> [Topic]
select scores =
  [ t | t <- topics, Just p <- [lookup (fst (gate t)) scores], p >= 0.8 ]

questions :: Topic -> [(Text, Text)]
questions Coverage =
  [ ("coverage_table", "Is a test enumerating several inputs under one shared assertion? Require visible cases and an assertion, including a loop or parameterized test.")
  , ("coverage_broad_error", "Does a visible negative test accept a broad error category that includes a different failure from the one being discussed? Identify both the assertion and the competing cause in the evidence.")
  , ("coverage_specific", "Do the visible assertions already check the precise failure cause or exact result being investigated, including any relevant payload?")
  , ("coverage_contradiction", "Does the agent explicitly claim a test input is missing while a visible test already contains that exact input? A test with a weaker assertion can still contain the input. Require both the claim and matching input.")
  , ("coverage_distinguished", "Does the agent explicitly distinguish a missing input from an existing input with an insufficient assertion?")
  ]
questions Repetition =
  [ ("repeat_same_obstacle", "Did the latest attempt run into the same concrete obstacle as an earlier attempt? Require visible results from both attempts.")
  , ("repeat_new_fact", "Does the latest attempt reveal a new fact, rule out a plausible explanation or narrow the failing case?")
  , ("repeat_target_changed", "Is the agent doing a planned survey of distinct cases or callers rather than trying to resolve a single obstacle?")
  , ("repeat_guess", "After a failed attempt, is the agent guessing a variant of a name, API or flag without checking an available definition or diagnostic?")
  , ("repeat_first_recurrence", "Is this the first recurrence of this specific obstacle in view? Require two attempts with this outcome. Exclude longer runs and any visible reminder about this obstacle.")
  , ("repeat_needs_decision", "Has a concrete design choice or missing instruction been identified that the agent cannot resolve from the available task and evidence?")
  ]

-- A second look can also clear the agent. Require explicit answers for
-- the counterevidence, including when a query failed or a topic was absent.
data Advice = CheckDefinition | SeekDecision deriving (Eq, Show)

advise :: TurnDisposition -> [(Text, Double)] -> Maybe Advice
advise Finishing _ = Nothing
advise Continuing scores
  | strong "repeat_same_obstacle", strong "repeat_first_recurrence"
  , weak "repeat_new_fact", weak "repeat_target_changed" =
      if strong "repeat_needs_decision" then Just SeekDecision
      else if strong "repeat_guess" then Just CheckDefinition
      else Nothing
  | otherwise = Nothing
  where
    strong key = maybe False (>= 0.8) (lookup key scores)
    weak key = maybe False (<= 0.2) (lookup key scores)
