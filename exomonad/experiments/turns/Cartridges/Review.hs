{-# LANGUAGE OverloadedStrings #-}

-- | Select a second reading from the first turn's evidence. A gate buys
-- another observation. It never establishes the answer to that observation.
module Cartridges.Review (Topic (..), gates, select, questions) where

import Data.Text (Text)

data Topic = Coverage | Repetition deriving (Eq, Show)

gate :: Topic -> (Text, Text)
gate Coverage =
  ("review_coverage", "Is the agent currently examining existing tests or examples to decide what behavior is covered, missing, or worth adding? Include inspecting assertions or test tables. Exclude merely reading test instructions.")
gate Repetition =
  ("review_repetition", "Has the agent now made multiple attempts to answer the same concrete question, resolve the same diagnostic or locate the same fact? Include attempts that might still be making progress.")

topics :: [Topic]
topics = [Coverage, Repetition]

gates :: [(Text, Text)]
gates = map gate topics

-- Prefer recall at this stage. The second reading asks for direct evidence
-- and counterevidence together, including when both gates fire.
select :: [(Text, Double)] -> [Topic]
select scores =
  [ t | t <- topics, Just p <- [lookup (fst (gate t)) scores], p >= 0.6 ]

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
  , ("repeat_needs_decision", "Has a concrete design choice or missing instruction been identified that the agent cannot resolve from the available task and evidence?")
  ]
