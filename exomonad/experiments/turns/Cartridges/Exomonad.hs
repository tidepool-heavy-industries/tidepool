{-# LANGUAGE OverloadedStrings #-}

module Cartridges.Exomonad (notebook, commands, calls, pages, results) where

import Data.Text (Text)

notebook :: [(Text, Text)]
notebook =
  -- Notebook state and API discovery
  [ ("binding_reuse", "Does the current cell build on a value bound by a previous cell?")
  , ("value_retyped", "Does the current cell copy a displayed value by hand when the previous cell already bound it?")
  , ("render_roundtrip", "Does the current code parse a displayed Haskell value to recover fields available on the original value?")
  , ("bare_result", "Does the agent expect a bare notebook expression to print its value in the current turn?")
  , ("guessed_signature", "After a type error, does the current cell try another guess at the same API's signature?")
  , ("scope_lookup", "Does the current cell use notebook introspection to resolve an uncertain name or type?")
  , ("lost_binding", "Does the current cell rely on a name from an earlier cell that failed before publishing its bindings?")
  , ("effect_replay", "Does the current retry repeat a side effect that a previous failed cell already completed?")
  , ("draft_assumed_live", "Does the current turn treat a workspace source edit as active before a successful reload?")

  -- Composition and context
  , ("helper_extracted", "Does the agent now package a repeated sequence of tool calls as a reusable Haskell function?")
  , ("typed_handoff", "Does the current cell pass a structured result directly into the next operation?")
  , ("branch_in_cell", "Does the current cell use a typed outcome to choose which effect to execute next?")
  , ("reflect_reuse", "Does the current cell use reflect to recover an earlier instruction or result?")
  , ("jev_fanout", "Does the current code ask several independent Jev questions about one shared state in a single request?")
  , ("jev_serial", "Does the current code make separate Jev calls for independent questions over identical evidence?")

  -- Hosted agents and coordination
  , ("idle_spawn", "Does the current turn expect a newly spawned child to start work from its spawn instructions alone?")
  , ("typed_request", "Does the current turn give a hosted child a concrete task through a typed request?")
  , ("shared_write_collision", "Does the current assignment give two agents in the same checkout overlapping edits to the same files?")
  , ("fork_drift", "Does the current turn assume a child saw a decision made after the conversation it forked from?")
  , ("progress_as_reply", "Does the current turn treat a child's progress update as its final reply?")
  , ("cancel_scope", "Does the current turn assume that cancelling a wait also cancelled the underlying request?")
  , ("source_handoff", "Does the current handoff identify the exact revision the recipient should inspect?")
  ]

commands :: [(Text, Text)]
commands =
  [ ("retained_read", "Does the current turn retrieve missing output from the original command session?")
  , ("rerun_for_output", "Does the current turn rerun a command solely to see output still available from its earlier session?")
  , ("poll_loop", "Is the current turn another status poll of the same running job with no intervening useful work?")
  , ("completion_routed", "Does the current code arrange for a job's completion to trigger the next action?")
  , ("launch_as_result", "Does the current turn treat a background job's launch receipt as proof that the job finished?")
  , ("overlap", "Does the current turn advance independent work while an earlier job is still running?")
  ]

calls :: [(Text, Text)]
calls =
  [ ("manual_loop", "Is the current turn another iteration of the same tool sequence with only the target changing?")
  , ("duplicate_read", "Does the current turn reread an unchanged file region already visible in full in previous turns?")
  ]

pages :: [(Text, Text)]
pages =
  [ ("page_churn", "Does the agent now reopen a page it just displaced from the same slot because it needs both pages for comparison?")
  , ("stale_page", "Does the agent treat historical page contents as current after a visible edit of the same lines?")
  ]

results :: [(Text, Text)]
results =
  [ ("dispatch_refused", "Does the current tool result say an invalid argument prevented the requested operation from starting?")
  , ("dispatch_repair", "Does the current turn correct the tool input rejected in a previous turn and get the intended operation to run?")
  ]
