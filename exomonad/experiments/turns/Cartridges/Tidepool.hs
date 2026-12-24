{-# LANGUAGE OverloadedStrings #-}

module Cartridges.Tidepool (questions) where

import Data.Text (Text)

questions :: [(Text, Text)]
questions =
  -- The owner should make the invariant hold for every caller.
  [ ("second_owner", "Do the changes give two components independent authority to decide the same fact?")
  , ("caller_precheck", "Do the changes rely on every caller remembering a precondition the owner could enforce?")
  , ("bypass", "Do the changes leave an older entry point that skips the new admission checks?")
  , ("owner_check", "Do the changes move a repeated check into the one operation that issues the checked value?")
  , ("schema_copy", "Do the changes hand-copy a list of fields or labels already defined by the producer?")
  , ("single_projection", "Do the changes derive every consumer's view from one authoritative record?")
  , ("mechanism_removed", "Do the changes eliminate an entire processing step by using information already available upstream?")

  -- Evidence must belong to the observation it purports to describe.
  , ("shape_only", "Do the changes accept a well-formed receipt without checking which request produced it?")
  , ("count_only", "Do the changes accept matching counts as proof that the expected entries are present?")
  , ("parallel_scores", "Do the changes store a second editable copy of judgments alongside the original answers?")
  , ("unbound_score", "Do the changes trust a reported score that could disagree with the recorded answer?")
  , ("positional_join", "Do the changes match observations by list position even though stable identities are available?")
  , ("display_identity", "Do the changes use a display label to identify the owner of a resource?")
  , ("duplicate_loss", "Do the changes silently overwrite conflicting observations keyed by the same identity?")
  , ("missing_zero", "Do the changes turn an unobserved measurement into a measured zero?")
  , ("exact_origin", "Do the changes check that retained evidence belongs to this exact operation before using it?")
  , ("answer_projection", "Do the changes derive a reported score directly from the recorded answer for that question?")

  -- Make incompatible states impossible to construct.
  , ("flag_state", "Do the changes use flags and optional fields that can express contradictory lifecycle states?")
  , ("enum_states", "Do the changes use distinct variants to tie each lifecycle state to exactly the data it requires?")
  , ("string_control", "Do the changes branch on the wording of a rendered error?")
  , ("typed_cause", "Do the changes preserve a typed failure cause across the actor reply boundary?")
  , ("unreadable_absent", "Do the changes interpret a failed storage read as proof that the record is absent?")
  , ("cleanup_assumed", "Do the changes treat task completion as proof that its resources were released?")
  , ("cleanup_bypass", "Can failure while gathering diagnostics return before restoring state changed by the operation?")
  , ("lossy_identity", "Do the changes convert distinct valid inputs into the same identifier through quoting, trimming or replacement characters?")
  , ("sibling_bypass", "Does a second visible consumer of the same producer still bypass the new fix?")
  , ("detached_metadata", "Do the changes pass a value onward while dropping the metadata needed to interpret it?")
  , ("checked_constructor", "Do the changes restrict construction of an admitted value to the owner that checks it?")

  -- Source selection, publication and recovery.
  , ("inventory_selection", "Do the changes infer the dependencies selected for execution from all available artifacts?")
  , ("global_conflict", "Do the changes reject retained alternatives that conflict only if selected together?")
  , ("binding_drift", "Do the changes resolve a compiled cell's references against today's bindings when it resumes?")
  , ("pinned_selection", "Do the changes carry the original dependency selection through publication and recovery?")
  , ("restart_recapture", "Do the changes recover a missing committed input by reading the current workspace?")
  , ("replayed_effect", "Do the changes repeat an effect whose previous outcome is still unknown?")
  , ("stale_settlement", "Do the changes allow a late result from a prior actor incarnation to settle a new request?")

  -- Costs that grow with history or with the support library.
  , ("whole_module", "Do the changes prepare an entire support module to reach a few binding groups?")
  , ("history_scan", "Do the changes scan the whole conversation on each turn to retrieve a short suffix?")
  , ("snapshot_fanout", "Do the changes copy the same immutable snapshot into every consumer?")
  , ("rewrite_graph", "Do the changes re-encode a whole dependency graph for a small metadata update?")
  , ("worker_affinity", "Do the changes discard a warm compiler session even when its worker is available?")
  , ("fragment_reuse", "Do the changes reuse unchanged certified fragments when a cell extends its dependency set?")
  , ("shared_reference", "Do the changes replace repeated snapshots with exact references to shared immutable evidence?")
  ]
