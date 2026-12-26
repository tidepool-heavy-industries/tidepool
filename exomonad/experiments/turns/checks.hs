import qualified Browse
import qualified Cartridges.Advice as Advice
import qualified Cartridges.Review as Review
import qualified Tidepool.Agent.Contract as Agent
import qualified Tidepool.Command.Tools as Command
import qualified TurnContext as Context
import qualified Tidepool.Effects.Core as Core
import qualified TurnEvents as Events
import qualified Jev.Operators as J
import qualified Jev.Recording as Recording
import qualified Tidepool.Aeson.Value as Json
import Data.Text (Text)
import qualified Data.Text as DT

let turn key items = Core.ConversationTurn key (Core.TurnCompleted Nothing) [] Nothing Nothing items
let selection = Browse.Input "tests" "checks.hs" 1 10
let pageOrigin = Json.object ["kind" Json..= Json.String "embedded", "run" Json..= Json.String "r", "actor" Json..= Json.String "/root", "incarnation" Json..= Json.String "1"]
let pageOp = Json.object ["origin" Json..= pageOrigin, "request_id" Json..= Json.String "req", "call_id" Json..= Json.String "call"]
let pageItem result = Json.object ["status" Json..= Json.String "committed", "value" Json..= (result :: Either Text Browse.Page)]
let pageReceipt entries = Json.encodeValue (Json.object ["nativeResult" Json..= Json.object ["version" Json..= (1 :: Int), "kind" Json..= Json.String "workbench", "operation" Json..= pageOp, "body" Json..= Json.object ["status" Json..= Json.String "committed", "items" Json..= (entries :: [Json.Value])]]])
let successItem = pageItem (Right (Browse.Page selection "page"))
let readPage = pageReceipt [successItem]
let rejected = [pageReceipt [successItem, successItem], pageReceipt [pageItem (Left "read failed")], "malformed", "a tool printed " <> readPage]
let spacedSelection = Browse.Input " tests " "checks.hs" 1 10
let spacedPage = pageReceipt [pageItem (Right (Browse.Page spacedSelection "page"))]
let otherPathSelection = Browse.Input "tests" "Browse.hs" 20 30
let otherPathPage = pageReceipt [pageItem (Right (Browse.Page otherPathSelection "other page"))]
let items = [Core.TurnToolCall "a" "bash" "check", Core.TurnToolCall "b" "bash" "other", Core.TurnToolResult "b" "OK", Core.TurnToolResult "a" "failed"]
let past = turn "prior" items
let issued = turn "now" [Core.TurnMessage Core.RoleUser "Fix the parser"]
let later = turn "later" [Core.TurnMessage Core.RoleUser "Unrelated"]
let reflected = Context.history 320 "now" (Right [past, issued, later])
let clip text = Json.object ["text" Json..= Json.String text, "truncated" Json..= False]
let expected = Json.object ["call" Json..= Json.String "a", "tool" Json..= Json.String "bash", "arguments" Json..= clip "check", "result" Json..= clip "failed"]
let paired = Context.activity 1 100 items == Json.object ["assistant" Json..= clip "", "calls" Json..= [expected], "more_calls" Json..= True]
let earlier = Json.object ["request" Json..= Json.String "prior", "activity" Json..= Context.activity 2 320 items]
let late = turn "late" []
let (_, window, retained) = Context.history 320 "late" (Right (issued : replicate 8 past ++ [late]))
let sample = Json.object ["current" Json..= Context.activity 4 1200 (Core.TurnMessage Core.RoleAssistant "Done" : items), "previous" Json..= [earlier], "instructions" Json..= retained, "changes" Json..= clip "+ test"]
let (names, queryPlan) = Events.plan sample
let (bare, _) = Events.plan (Json.object ["current" Json..= Context.activity 4 1200 items])
let (pending, _) = Events.plan (Json.object ["current" Json..= Context.activity 1 1200 [Core.TurnToolCall "a" "haskell" "pure ()"]])
let (report, _) = Events.plan (Json.object ["current" Json..= Context.activity 1 1200 [Core.TurnMessage Core.RoleAssistant "Done"]])
let visible n xs = fst (Events.plan (Json.object ["current" Json..= Context.activity n 1200 xs]))
let notebooks = length . filter (== ("exomonad_binding_reuse" :: Text))
let syncCall = Core.TurnToolCall "h" "haskell_sync" "pure ()"
let syncPending = visible 1 [syncCall]
let syncDone = visible 1 [syncCall, Core.TurnToolResult "h" "()"]
let both = visible 2 [Core.TurnToolCall "a" "haskell" "pure ()", syncCall]
let shellCall = Core.TurnToolCall "s" "bash" "echo haskell_sync"
let mention = visible 1 [shellCall, Core.TurnToolResult "s" "haskell_sync"]
let orphan = visible 1 [Core.TurnToolResult "h" "haskell_sync"]
let nearName = visible 1 [Core.TurnToolCall "h" "haskell_sync_extra" "pure ()"]
let hidden = visible 1 [shellCall, syncCall]
let prior = fst (Events.plan (Json.object ["previous" Json..= [Json.object ["activity" Json..= Context.activity 1 1200 [syncCall]]]]))
let prose = visible 1 [Core.TurnMessage Core.RoleAssistant "Next I will call haskell_sync."]
let browsing = Context.activity 1 1200 [Core.TurnToolCall "a" "browse" "{}"]
let pageQuestions value = "exomonad_page_churn" `elem` fst (Events.plan value)
let pageGroups = pageQuestions (Json.object ["current" Json..= browsing]) && pageQuestions (Json.object ["previous" Json..= [Json.object ["activity" Json..= browsing]]]) && "exomonad_page_churn" `notElem` names
let shell command = Agent.ToolCall "bash" (Json.object ["cmd" Json..= Json.String command])
let call = shell "set -e\ncat > test.py"
let result facts = Agent.ToolResult "bash" Nothing 1 facts "passed"
let receipt clean = result (Json.toJSON (Command.ObservedCommand "s" Command.Finished (Just True) (Just (Command.OutcomeExited 0)) (Just clean) (Just 6) (Just 0) 1 True))
let success = receipt Command.CleanupClean
Agent.Annotated "kept" <- Advice.after (Just (\_ _ -> pure (Agent.Annotated "kept"))) call success
Agent.NoAnnotation <- Advice.after Nothing call (result Json.Null)
let gated = ["engineering_completion_claim", "engineering_scope_drift", "tidepool_exact_origin"] :: [Text]
Right ready <- pure (J.prepareQuery J.jevLatest queryPlan)
[onlyGroup] <- pure (J.queryGroups ready)
observed <- J.executeQuery ready
let records = J.recordings observed
Right archive <- pure (Json.eitherDecodeValue (Recording.encodeArchive (Recording.recordingArchive records)))
let matches = case J.result observed of
      Right scores -> Events.replay (names, queryPlan) archive == Right scores
      Left _ -> False
let refused plan = case J.prepareQuery J.jevLatest plan of
      Right prepared -> case J.result (J.replayQuery prepared records) of
        Left (J.ReplayFailed (J.ChangedRequest 0)) -> True
        _ -> False
      Left _ -> False
let changedQuestions = queryPlan <* J.question (J.rawState sample) #extra (J.noul "Was a file renamed?")
let topics = Review.select [("review_coverage", 0.8), ("review_repetition", 0.85), ("review_survey", 0.95)]
let (deepNames, deepQuery) = Events.reviewPlan topics sample
Right deepReady <- pure (J.prepareQuery J.jevLatest deepQuery)
let projected key = Json.encodeValue (Json.object ["resultRef" Json..= Json.object ["resultCall" Json..= Json.String key], "items" Json..= [Json.object ["output" Json..= Json.String "real lines"]]])
let readResult body = Context.activity 1 500 [Core.TurnToolCall "p" "browse" "{}", Core.TurnToolResult "p" body]
let singleCall callField name args result = Json.object
      [ "assistant" Json..= clip ""
      , "calls" Json..= [Json.object ["call" Json..= callField, "tool" Json..= Json.String name, "arguments" Json..= clip args, "result" Json..= result]]
      , "more_calls" Json..= False
      ]
let missingResult = Context.activity 1 100 [Core.TurnToolCall "a" "bash" "check"]
let duplicateResult = Context.activity 1 100 [Core.TurnToolCall "a" "bash" "check", Core.TurnToolResult "a" "one", Core.TurnToolResult "a" "two"]
let mismatchedReceipt = Context.activity 1 500 [Core.TurnToolCall "p" "browse" "{}", Core.TurnToolResult "p" (projected "q")]
let callId160 = DT.replicate 160 "a"
let callId161 = DT.replicate 161 "a"
let boundaryCall key = Context.activity 1 100 [Core.TurnToolCall key "bash" "check", Core.TurnToolResult key "OK"]
let stuck = [("repeat_same_obstacle", 0.95), ("repeat_first_recurrence", 0.9), ("repeat_new_fact", 0.1), ("repeat_target_changed", 0.15), ("repeat_guess", 0.93)] :: [(Text, Double)]
let paging = [("survey_moving", 0.95), ("survey_first_pair", 0.9), ("survey_comparison", 0.2), ("survey_slots", 0.1)] :: [(Text, Double)]
let guidance = Review.advise Agent.Continuing
let checks =
      [ ("completed_page", Browse.previous "tests" readPage == Just (selection, Core.ResultReference "r" "/root" "1" "req" "call"))
      , ("other_slot", Browse.previous "code" readPage == Nothing)
      , ("unmatched_pages", all (\body -> Browse.previous "tests" body == Nothing) rejected)
      , ("exact_slot_whitespace",
          Browse.previous "tests" spacedPage == Nothing
          && Browse.previous "tests " readPage == Nothing
          && Browse.previous " tests " spacedPage == Just (spacedSelection, Core.ResultReference "r" "/root" "1" "req" "call"))
      , ("slot_identity_across_paths",
          Browse.previous "tests" otherPathPage == Just (otherPathSelection, Core.ResultReference "r" "/root" "1" "req" "call")
          && Browse.previous "Browse.hs" otherPathPage == Nothing)
      , ("page_questions", pageGroups)
      , ("history_output", readResult (projected "p") == readResult "real lines" && readResult (projected "wrong") /= readResult "real lines")
      , ("review_skip", null (Review.select []) && null (Review.select [("review_coverage", 0.79)]))
      , ("review_scope", Review.select [("review_repetition", 0.8)] == [Review.Repetition])
      , ("review_batch", topics == [Review.Coverage, Review.Repetition, Review.Survey] && Events.validLabels deepNames && length (J.queryGroups deepReady) == 1)
      , ("survey_requires_history", "review_survey" `elem` names && "review_survey" `notElem` bare)
      , ("advise_slots", guidance paging == Just Review.TrySlots)
      , ("no_slots_on_gaps", all (\k -> guidance (filter ((/= k) . fst) paging) == Nothing) (map fst paging))
      , ("leave_comparisons_alone", all (\k -> guidance ((k, 0.9) : paging) == Nothing) ["survey_comparison", "survey_slots"])
      , ("no_repeat_survey", guidance (("survey_first_pair", 0.1) : paging) == Nothing)
      , ("prioritize_obstacle", guidance (stuck ++ paging) == Just Review.CheckDefinition)
      , ("advise_guess", guidance stuck == Just Review.CheckDefinition)
      , ("advise_choice", guidance (("repeat_needs_decision", 0.9) : stuck) == Just Review.SeekDecision)
      , ("no_guess_on_gaps", all (\k -> guidance (filter ((/= k) . fst) stuck) == Nothing) (map fst stuck))
      , ("leave_progress_alone", all (\k -> guidance ((k, 0.9) : stuck) == Nothing) ["repeat_target_changed", "repeat_new_fact"])
      , ("no_wake", Review.advise Agent.Finishing (stuck ++ paging) == Nothing)
      , ("call_pairing", paired)
      , ("missing_result", missingResult == singleCall (Json.String "a") "bash" "check" Json.Null)
      , ("duplicate_results", duplicateResult == singleCall (Json.String "a") "bash" "check" Json.Null)
      , ("mismatched_receipt_call_id", mismatchedReceipt == singleCall (Json.String "p") "browse" "{}" (clip (projected "q")))
      , ("call_id_boundary",
          DT.length callId160 == 160 && DT.length callId161 == 161
          && boundaryCall callId160 == singleCall (Json.String callId160) "bash" "check" (clip "OK")
          && boundaryCall callId161 == singleCall Json.Null "bash" "check" (clip "OK"))
      , ("history_anchor", reflected == ("recent", [earlier], [clip "Fix the parser"]))
      , ("older_task", window == replicate 6 earlier && retained == [clip "Fix the parser"])
      , ("gating", all (`elem` names) gated && all (`notElem` bare) gated && Events.validLabels bare)
      , ("tool_groups", "exomonad_jev_fanout" `notElem` names && "exomonad_jev_fanout" `elem` pending && "exomonad_retained_read" `elem` names && "exomonad_retained_read" `notElem` pending)
      , ("notebook_once", all ((== 1) . notebooks) [pending, syncPending, syncDone, both])
      , ("notebook_visible_calls_only", all ((== 0) . notebooks) [prose, mention, orphan, nearName, hidden, prior])
      , ("paired_dispatch", all (elem "exomonad_dispatch_refused") [syncDone, mention]
          && all (notElem "exomonad_dispatch_refused") [syncPending, orphan, prose])
      , ("result_groups", "engineering_check_failure" `elem` names && "engineering_check_failure" `notElem` pending && "engineering_verification" `notElem` report)
      , ("advice_gate", Advice.eligible call success && not (Advice.eligible call (receipt Command.CleanupUnknown)) && not (Advice.eligible call (result Json.Null)))
      , ("no_fabricated_edit", "engineering_diagnostic_response" `notElem` report && "engineering_recovery_confirmed" `notElem` pending)
      , ("skip_one_line", not (Advice.eligible (shell "cat test.py\n") success))
      , ("missing_anchor", Context.history 320 "other" (Right [past]) == ("anchor_missing", [], []))
      , ("unavailable", Context.history 320 "now" (Left Core.ReflectUnbound) == ("unbound", [], []))
      , ("cartridge_labels", Events.validLabels names)
      , ("bad_labels", not (any Events.validLabels [[], [""], ["one", "one"], ["bad.key"]]))
      , ("all_questions", map J.occurrenceScopes (J.groupOccurrences onlyGroup) == map (:[]) names)
      , ("one_record", length records == 1)
      , ("exact_replay", matches)
      , ("changed_input", refused (snd (Events.plan (Json.String "Changed evidence"))))
      , ("changed_questions", refused changedQuestions)
      ] :: [(Text, Bool)]
display (length names, checks)
True <- pure (all snd checks)
