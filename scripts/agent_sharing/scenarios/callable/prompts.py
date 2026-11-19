"""Notebook assignments for the callable transfer workflow."""

producer_prompt="""Use the Haskell notebook to launch ONE real producer in this workspace, issue its typed request, display its handle, then finish this turn. The operator must separately start the observer. Do not wait for this producer, poll it or run its returned closure here. Execute exactly the blocks below now. The operator has verified the imports and role spec; skip source reading and introspection. Retain any typed refusal in the transcript.

import qualified Persona.Trial as Trial
import qualified Tidepool.Agent.Contract as A
import Tidepool.Actors.Exomonad
import Tidepool.Inspection (display)
let producerOptions = (defaultSpawnOptions currentModel (A.defaultWorkbenchSpec @Trial.ReceiverEffects)) { spawnLabel = Just "producer", spawnInstructions = Just Trial.producerInstructions }
Right workerAgent <- spawnSubagent (FreshCtx Trial.producerInstructions) SameDir producerOptions

Right worker <- request @Trial.CommandAction workerAgent () (defaultRequestOptions { requestLabel = Just "producer" })
display (show worker)
"""
observer_prompt="""Capture the current model checkpoint which includes your already-published worker handle. Create ONE sibling observer that inherits the checkpoint in a distinct fork of the current checkout. Its first task extracts the actual function. Do not replace either actor, poll worker yourself, forget worker yet, or invoke the returned function here.

Right seed <- checkpoint currentModel "captured outstanding worker handle"
let observerOptions = (defaultSpawnOptions currentModel (A.defaultWorkbenchSpec @Trial.ReceiverEffects)) { spawnLabel = Just "observer", spawnInstructions = Just Trial.observerInstructions }
Right observerAgent <- spawnSubagent (ForkCtx seed) (ForkWorktree currentCheckout) observerOptions

Right firstObservation <- request @Text observerAgent ("EXTRACT" :: Text) defaultRequestOptions
Right extractedAck <- await (result firstObservation)
display extractedAck
"""
forget_prompt="""The observer saved its callable and acknowledged EXTRACTED. You are the owner of the issuing request. Use the haskell tool to forget exactly the original worker request, display confirmation only on the exact native ResponseForgotten outcome, then end the turn. Do not send the INVOKE request yet.
forgotten <- forgetResponse worker
case forgotten of { ResponseForgotten -> display ("CALLABLE_FORGOTTEN" :: Text) >> pure (); _ -> error "expected ResponseForgotten" }
"""
invoke_prompt="""The owner has forgotten the producer request. Reuse the SAME observer actor and ask it to call the function saved from its earlier poll. Display its actual returned directory. Do not start the command yourself or run it in the producer.
Right secondObservation <- request @Text observerAgent ("INVOKE" :: Text) defaultRequestOptions
Right receiverDirectory <- await (result secondObservation)
display receiverDirectory
"""
cleanup_prompt="""All evidence is retained. Release your captured checkpoint and retire the two existing actors. Show the native stop outcomes.
Right () <- releaseCheckpoint seed
stops <- mapM stopAgent [workerAgent,observerAgent]
display (show stops)
"""

recovery = ("After a compile rejection, inspect its publication and committed effects. "
            "Correct the rejected Haskell unit yourself, preserve established bindings, "
            "and continue the assignment. Reuse any already-issued actor, request or job. "
            "Keep the stated gate, actual function and typed results.")
