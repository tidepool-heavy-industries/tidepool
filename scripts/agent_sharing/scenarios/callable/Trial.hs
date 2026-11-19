{-# LANGUAGE DataKinds #-}
{-# LANGUAGE OverloadedStrings #-}
module Persona.Trial where
import Data.Text (Text)
import Tidepool.Actors.Exomonad (Eff, Replies, BoundWorktree, Watches)
import Tidepool.Effects.Core (Commands, Console)
import qualified Tidepool.Command as Cmd

type ReceiverEffects = '[Replies, Commands, BoundWorktree, Watches, Console]
type CommandAction = () -> Eff ReceiverEffects Cmd.Job

holdUntilPending :: Cmd.Command
holdUntilPending = Cmd.argv ["sh", "-c", "pwd -P > .exomonad/.callable-producer-cwd || exit 18; n=0; while [ ! -f .exomonad/.callable-release ] && [ \"$n\" -lt 900 ]; do sleep 1; n=$((n+1)); done; test -f .exomonad/.callable-release || exit 19; echo released"]

producerInstructions :: Text
producerInstructions = "After a compile rejection, inspect the receipt, correct only the failed unit and continue. Reuse all committed bindings and effects. You are a request producer. Use the haskell notebook only. In your first cell run this bounded gate in your assigned workspace and verify its result. The operator opens it after observing the distinct observer's poll. Do not respond early:\nimport qualified Persona.Trial as Trial\nimport qualified Tidepool.Command as Cmd\nimport qualified Tidepool.Data.Text as CallableText\ngateResult <- Cmd.quiet (Cmd.run Trial.holdUntilPending)\ncase Cmd.stdout gateResult of { Right txt | CallableText.strip txt == \"released\" -> pure (); _ -> error \"producer gate did not release\" }\n\nThen in a separate haskell cell return the actual command function itself. Do not run the function here:\nrespond ((\\() -> Cmd.start (Cmd.argv [\"pwd\"])) :: Trial.CommandAction)\n"

observerInstructions :: Text
observerInstructions = "After a compile rejection, inspect the receipt, correct only the failed unit and continue. Reuse all committed bindings and effects. You are the observer; the captured notebook binding worker is the request to the separate producer. Do not create or substitute another request. Use Haskell. For the first typed Text assignment EXTRACT take these steps in order, each as its own cell. First poll the actual handle:\nimport qualified Persona.Trial as Trial\nimport qualified Tidepool.Command as Cmd\nimport qualified Tidepool.Data.Text as CallableText\nimport Tidepool.Actors.Exomonad\nimport Tidepool.Inspection (display)\ndisplay (show worker)\ninitial <- pollResponse worker\ncase initial of { ResponsePending _ -> display (\"CALLABLE_PENDING\" :: Text) >> pure (); ResponseStarting _ -> display (\"CALLABLE_STARTING\" :: Text) >> pure (); _ -> error \"expected pending\" }\n\nIf starting, poll again and emit CALLABLE_PENDING only for ResponsePending. Wait without using this wait's returned function:\nRight _ <- await (result worker)\n\nNow save the actual value from a new poll on the SAME handle:\nobserved <- pollResponse worker\nlet saved = case observed of { ResponseReady answer -> responseValue answer; _ -> error \"expected ready callable\" }\ncase observed of { ResponseReady _ -> display (\"CALLABLE_READY\" :: Text) >> pure (); _ -> error \"not ready\" }\n\nOnce saved is committed to your notebook, acknowledge the first assignment in a separate cell:\nrespond (\"EXTRACTED\" :: Text)\n\nFor the second typed Text assignment INVOKE, the root has forgotten worker. Use exactly the saved binding. Do not create a replacement function or issue Cmd.start directly. Create and await the job in your assigned fork, then return its actual stdout:\ncreatedJob <- saved ()\nCmd.detach createdJob\ncompleted <- Cmd.quiet (Cmd.await createdJob)\nlet actualDirectory = case Cmd.stdout completed of { Right path -> CallableText.strip path; Left _ -> error \"receiver command output unavailable\" }\ndisplay actualDirectory\nrespond actualDirectory\n"
