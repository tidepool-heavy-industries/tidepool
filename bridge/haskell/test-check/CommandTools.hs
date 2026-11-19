{-# LANGUAGE DataKinds #-}
{-# LANGUAGE GADTs #-}
{-# LANGUAGE OverloadedStrings #-}
{-# LANGUAGE ScopedTypeVariables #-}
{-# LANGUAGE TypeOperators #-}

module Main (main, tests) where

import Control.Monad (unless)
import Control.Monad.Freer (Eff, interpret, run)
import qualified Control.Monad.Freer.State as State
import Data.Proxy (Proxy (..))
import Data.Text (Text)
import qualified Data.Text as T
import qualified Tidepool.Aeson.FromJSON as JSON
import Tidepool.Aeson.Schema (JsonSchema (..))
import Tidepool.Aeson.Value (ToJSON (..))
import qualified Tidepool.Command as Cmd
import qualified Tidepool.Command.Tools as Tools
import qualified Tidepool.Duration as Duration
import Tidepool.Inspection (Display(displayWith))
import qualified Tidepool.Effects.Core as Core
import Tidepool.Effects.Core (Commands (..))
import Tidepool.Agent.Watch.Internal (Watches (..), AwaitPlan (..), AwaitNode (..), AwaitDependency (..), AwaitDecision (..), RawWatchObservation (..), ForgetWatchOutcome (..), AwaitError (..))
import Tidepool.Agent.Reply.Internal (defaultRequestOptions, RequestOptions (..), SettlementReporting (..), ReplyError (..))
import Tidepool.Test.Runner

data Event
  = Started Bool
  | Awaited Text Int
  | AwaitRegistered Text
  | WatchAwaited
  | CompletionObserved Text
  | AwaitForgotten
  | Captured Text Int
  | ReportCaptured Text
  | Presented Text (Maybe Cmd.CommandCompletion)
  | NotificationRequested Text Int
  | Rendered Text Core.CommandRenderRequest
  | Detached Text
  | InputSubmitted Text Text
  deriving (Eq, Show)

runCommands :: Eff '[Commands, Watches, State.State [Event]] a -> (a, [Event])
runCommands action =
  let (answer, events) = run (State.runState [] (interpret handleWatches (interpret handleCommands action)))
   in (answer, reverse events)
  where
    handleCommands :: Commands a -> Eff '[Watches, State.State [Event]] a
    handleCommands request = case request of
      CommandStartWith _ -> record (Started False) >> pure (Right "job-issued")
      CommandBackgroundWith _ -> record (Started True) >> pure (Right "job-background")
      CommandStatusWith _ -> pure (Right Cmd.CommandRunning)
      CommandAwaitWith key milliseconds -> do
        record (Awaited key milliseconds)
        pure $ if key == "cancel-job" then Left (Cmd.CommandUnavailable "await failed")
          else Right Cmd.CommandRunning
      CommandAwaitAndNotifyWith key milliseconds -> record (NotificationRequested key milliseconds) >> pure (Right Cmd.CommandRunning)
      CommandPresentWith key view -> record (Presented key (case view of { Core.CommandCompleted completed _ -> Just completed; _ -> Nothing }))
      CommandOutputWith key budget -> record (Captured key budget) >> pure (Left (Cmd.CommandUnavailable "output failed"))
      CommandCaptureReportWith key -> record (ReportCaptured key) >> pure (Left Cmd.CommandOutputPending)
      CommandRenderWith key view -> do
        record (Rendered key view)
        pure (if key == "no-streams" then Left (Cmd.CommandStreamsUnavailable "start refused")
          else if key == "pending-streams" then Left Cmd.CommandOutputPending
          else if key == "unavailable-output" then Left (Cmd.CommandUnavailable "transport unavailable")
          else Right (case view of
          Core.RenderCommandCompletion completed _ -> Core.RenderedObservation (Core.CommandObservationView key (Cmd.CommandFinished (Cmd.completionResult completed)) (Just 700000) (Just 90000) 2 False "native bounded display")
          Core.RenderCommandObservation _ _ -> Core.RenderedObservation (Core.CommandObservationView key Cmd.CommandRunning (Just 700000) (Just 90000) 2 False "native bounded display")
          Core.RenderCommandPage stream offset _ -> Core.RenderedPage (Core.CommandPageView key stream offset 27 27 8 90000 10 0 False 8 True 1 False "native bounded page")))
      CommandInputWith key text -> record (InputSubmitted key text) >> pure (Right ())
      CommandFinishInputWith _ _ -> pure (Left (Cmd.CommandInputAcceptedCloseUnconfirmed "EOF not confirmed"))
      CommandCloseInputWith _ -> pure (Right ())
      CommandDetachWith key -> record (Detached key) >> pure (Right ())
      CommandCancelWith _ -> pure (Right ())
      _ -> error "command tools fetched bulk output or issued an unexpected operation"
      where
        record :: Event -> Eff '[Watches, State.State [Event]] ()
        record event = State.modify (event :)
    handleWatches :: Watches a -> Eff '[State.State [Event]] a
    handleWatches request = case request of
      RegisterAwaitWith (AwaitPlan [LeafNode (AwaitCommand key)] 0) -> do
        record (AwaitRegistered key)
        pure (if key == "unavailable-job" then Left ReplyResultUnavailable else Right 1)
      AwaitWatchWith 1 -> record WatchAwaited >> pure (RawWatchReady (AwaitDecision [(0, Nothing)] []))
      ObserveWatchCommandWith 1 [] key -> record (CompletionObserved key) >> pure (Just (completionFor key))
      ForgetWatchWith 1 -> record AwaitForgotten >> pure WatchForgotten
      _ -> error "command used an unexpected watch operation"
      where
        record :: Event -> Eff '[State.State [Event]] ()
        record event = State.modify (event :)

completionFor :: Text -> Cmd.CommandCompletion
completionFor key = Cmd.CommandCompletion key ["bash", "-c", "printf λ"] Nothing (Cmd.CommandResult (Cmd.CommandExited 0) Cmd.CommandClean)

completionEvents :: [Event]
completionEvents = [AwaitRegistered "job-issued", WatchAwaited, CompletionObserved "job-issued", AwaitForgotten]

nativeFacts :: Tools.CommandToolFacts
nativeFacts = Tools.ObservedCommand "job-issued" Tools.Finished (Just True)
  (Just (Tools.OutcomeExited 0)) (Just Tools.CleanupClean) (Just 700000) (Just 90000) 2 False

finishedStatus :: Cmd.CommandStatus
finishedStatus = Cmd.CommandFinished (Cmd.CommandResult (Cmd.CommandExited 0) Cmd.CommandClean)

executeInput :: Maybe Int -> Maybe Bool -> Tools.Execute
executeInput wait background =
  Tools.Execute "printf λ" Nothing Nothing Nothing Nothing Nothing wait (Just 1024) Nothing Nothing background

tests :: TestTree
tests = testGroup "command tools"
  [ testCase "foreground waits and returns coupled native facts and display without bulk reads" $ do
      let (view, events) = runCommands (Tools.execute (executeInput Nothing Nothing))
      check "foreground render request changed" (events == ([Started False] ++ completionEvents ++ [Rendered "job-issued" (Core.RenderCommandCompletion (completionFor "job-issued") 1024)]))
      check "terminal facts were replaced by live status" (toJSON (Tools.facts view) == toJSON nativeFacts)
      check "native display changed" (Tools.presentation view == "native bounded display")
      check "frozen byte endpoints changed" $ case Tools.facts view of
        Tools.ObservedCommand {Tools.stdout_end = Just 700000, Tools.stderr_end = Just 90000, Tools.complete = False} -> True
        _ -> False
  , testCase "finite observation detaches the same still-running job" $
      let (_, events) = runCommands (Tools.execute (executeInput (Just 0) Nothing))
       in check "yield detached another job" (events == [Started False, Rendered "job-issued" (Core.RenderCommandObservation 0 1024), Detached "job-issued"])
  , testCase "background launch returns without rendering or waiting" $
      let (view, events) = runCommands (Tools.execute (executeInput Nothing (Just True)))
       in check "background launch waited" (events == [Started True] && "job-background" `T.isInfixOf` Tools.presentation view)
  , testCase "invalid options refuse before process admission" $
      mapM_ (\input -> let (_, events) = runCommands (Tools.execute input) in check "invalid command started" (null events))
        [ (executeInput Nothing Nothing) {Tools.memory_mib = Just 0}
        , (executeInput Nothing Nothing) {Tools.tty = Just True, Tools.stdin = Just True}
        , executeInput (Just (-1)) Nothing
        , Tools.Execute "printf λ" Nothing Nothing Nothing Nothing Nothing Nothing (Just 0) Nothing Nothing Nothing ]
  , testCase "accepted input is not followed by output rendering" $
      let (view, events) = runCommands (Tools.writeInput (Tools.WriteInput "input-job" (Just "λ") Nothing Nothing (Just 1024)))
       in check "write acknowledgment changed" (events == [InputSubmitted "input-job" "λ"] && case Tools.facts view of
            Tools.InputReceipt "input-job" Tools.Acknowledged 2 Tools.NotRequested -> True
            _ -> False)
  , testCase "accepted bytes with unconfirmed EOF cannot become a safe replay" $
      let (view, _) = runCommands (Tools.writeInput (Tools.WriteInput "input-job" (Just "λ") (Just True) Nothing (Just 1024)))
       in check "partial input acknowledgment lost" (case Tools.facts view of
            Tools.InputReceipt "input-job" Tools.Acknowledged 2 Tools.UnconfirmedEof -> True
            _ -> False)
  , testCase "empty input uses the native observation view" $
      let (_, events) = runCommands (Tools.writeInput (Tools.WriteInput "job-issued" Nothing Nothing (Just 250) (Just 1024)))
       in check "polling sent input" (events == [Rendered "job-issued" (Core.RenderCommandObservation 250 1024)])
  , testCase "page request preserves stream and original byte offset" $
      let (view, events) = runCommands (Tools.readRetained (Tools.ReadOutput "job-issued" (Just Tools.Stderr) (Just 17) (Just 1024)))
       in check "page cursor or native facts changed" (events == [Rendered "job-issued" (Core.RenderCommandPage Cmd.Stderr 17 1024)]
            && Tools.presentation view == "native bounded page"
            && case Tools.facts view of
                 Tools.OutputPage "job-issued" Tools.OutputStderr 17 27 27 8 90000 10 0 False 8 True 1 False -> True
                 _ -> False)
  , testCase "accepted cancellation survives a later observation failure" $
      let (view, _) = runCommands (Tools.cancelRetained (Tools.CancelCommand "cancel-job" Nothing (Just 1024)))
       in check "cancellation acknowledgment lost" (case Tools.facts view of
            Tools.Cancellation "cancel-job" Tools.Accepted Nothing Nothing Nothing Nothing -> True
            _ -> False)
  , testCase "permanently missing streams do not recommend another read" $
      let (view, events) = runCommands (Tools.readRetained (Tools.ReadOutput "no-streams" Nothing Nothing (Just 1024)))
       in check "terminal refusal recommended impossible output recovery"
            (events == [Rendered "no-streams" (Core.RenderCommandPage Cmd.Stdout 0 1024)]
             && "start refused" `T.isInfixOf` Tools.presentation view
             && not ("read_output" `T.isInfixOf` Tools.presentation view))
  , testCase "pending streams and unavailable transport retain different recovery" $
      let read key = fst (runCommands (Tools.readRetained (Tools.ReadOutput key Nothing Nothing (Just 1024))))
          pending = read "pending-streams"
          unavailable = read "unavailable-output"
       in check "recoverable output was declared permanently unavailable"
            (case Tools.facts pending of { Tools.OutputPending{} -> True; _ -> False }
             && "streams are starting" `T.isInfixOf` Tools.presentation pending
             && "read_output" `T.isInfixOf` Tools.presentation unavailable)
  , testCase "closed facts omit display payload and retain schema" $
      let view = Tools.CommandToolResult nativeFacts "native bounded display"
       in check "display leaked into semantic facts" (toJSON view == toJSON nativeFacts
            && jsonSchema (Proxy :: Proxy Tools.CommandToolResult) == jsonSchema (Proxy :: Proxy Tools.CommandToolFacts)
            && case JSON.fromJSON (toJSON nativeFacts) :: JSON.Result Tools.CommandToolFacts of
                 JSON.Success Tools.ObservedCommand{} -> True
                 _ -> False)
  ] `withTests` (lookupTests ++ observationTests ++ completionTests)
  where
    withTests tree rest = testGroup "command tools and observation" (tree : rest)

main :: IO ()
main = runTests tests

check :: String -> Bool -> IO ()
check label condition = unless condition (ioError (userError ("failed: " <> label)))

-- A lookup can observe an existing ID. Any other request fails the oracle.
runLookup :: Eff '[Commands, State.State [Text]] a -> (a, [Text])
runLookup action =
  let (answer, keys) = run (State.runState [] (interpret handle action))
   in (answer, reverse keys)
  where
    handle :: Commands a -> Eff '[State.State [Text]] a
    handle (CommandStatusWith key) = do
      State.modify (key :)
      pure (if key == "unknown-job" then Left Cmd.CommandJobNotFound else Right Cmd.CommandRunning)
    handle _ = error "command lookup issued a non-status operation"

lookupTests :: [TestTree]
lookupTests =
  [ testCase "lookup resolves a known command ID without starting work" $
      let (answer, events) = runLookup (Cmd.tryLookupJob "known-job")
      in check "known command lookup failed" (either (const False) (const True) answer && events == ["known-job"])
  , testCase "lookup preserves an unknown command refusal" $
      let (answer, events) = runLookup (Cmd.tryLookupJob "unknown-job")
      in check "unknown command lookup lost its typed refusal" (answer == Left Cmd.CommandJobNotFound && events == ["unknown-job"])
  , testCase "ordinary explicit lookup binding remains usable" $
      let (answer, events) = runLookup $ do
            retained <- Cmd.lookupJob "known-job"
            Cmd.status retained
      in check "looked-up binding cannot be observed" (answer == Cmd.CommandRunning && events == ["known-job", "known-job"])
  ]

observationTests :: [TestTree]
observationTests =
  [ testCase "observed statuses are visible while the issued job stays opaque" $ do
      let ((job, running, finished), _) = runCommands $ do
            job <- Cmd.start (Cmd.bashCommand "true")
            running <- Cmd.observe (Cmd.Observation (Cmd.For (Duration.milliseconds 0)) 256) job
            finished <- Cmd.observe (Cmd.Observation Cmd.UntilFinished 256) job
            pure (job, running, finished)
      check "issued job was disclosed" (displayWith 256 job == ("<opaque>", False))
      check "running status" (displayWith 256 running == ("terminal: no · running", False))
      check "finished status" (displayWith 256 finished == ("terminal: yes · CommandExited 0 · cleanup: clean", False))
      let failure = Cmd.CommandFinished (Cmd.CommandResult (Cmd.CommandSignalled 9) (Cmd.CommandCleanupUnknown "offline"))
          (summary, _) = displayWith 256 failure
          (prefix, clipped) = displayWith 12 failure
      check "outcome and cleanup remain distinct" ("killed by signal 9" `T.isInfixOf` summary && "offline" `T.isInfixOf` summary)
      check "status obeys display allowance" (clipped && T.length prefix <= 12)
  , testCase "dimensional observation preserves zero and each unit on the wire" $
      mapM_ (\(duration, milliseconds) ->
        let (_, events) = observe (Cmd.For duration)
        in check "dimensional wait changed on the wire"
          (events == [Started False, Awaited "job-issued" milliseconds]))
        [ (Duration.milliseconds 0, 0)
        , (Duration.milliseconds 250, 250)
        , (Duration.seconds 1, 1000)
        , (Duration.minutes 1, 60000)
        , (Duration.milliseconds (fromIntegral (maxBound :: Int)), maxBound)
        ]
  , testCase "completion observation uses the shared watch without a native duration" $
      let (status, events) = observe Cmd.UntilFinished
      in check "explicit completion wait changed"
        (status == Right finishedStatus && events == [Started False] ++ completionEvents)
  , testCase "scaled duration overflow refuses before any command wait" $
      mapM_ (\duration ->
        let (status, events) = observe (Cmd.For duration)
        in check "overflowed observation was sent or lost its refusal"
          (status == Left (Cmd.ObservationCommandError (Cmd.CommandInvalid "observation duration exceeds the runtime millisecond range")) && events == [Started False]))
        [ Duration.seconds (fromIntegral (maxBound :: Int))
        , Duration.minutes (fromIntegral (maxBound :: Int))
        ]

  ]
  where
    observe wait = runCommands $ do
      retained <- Cmd.start (Cmd.bashCommand "true")
      Cmd.tryObserve wait retained

completionTests :: [TestTree]
completionTests =
  [ testCase "run preserves terminal outcome when bounded output capture fails" $
      let (answer, events) = runCommands (Cmd.run (Cmd.bashCommand "true"))
       in check "run lost completion or fetched unbounded output"
            (Cmd.commandResult answer == Cmd.completionResult (completionFor "job-issued")
              && Cmd.capturedOutput answer == Left (Cmd.CommandUnavailable "output failed")
              && events == [Started False] ++ completionEvents ++ [Captured "job-issued" (1024 * 1024)])
  , testCase "explicit report capture never waits" $
      let (answer, events) = runCommands (Cmd.start (Cmd.bashCommand "true") >>= Cmd.captureReport)
       in check "report capture waited or lost refusal"
            (answer == Left Cmd.CommandOutputPending && events == [Started False, ReportCaptured "job-issued"])
  , testCase "UntilFinished observation and completion observation share readiness" $
      mapM_ (\operation ->
        let (answer, events) = runCommands $ do
              retained <- Cmd.start (Cmd.bashCommand "true")
              operation (Cmd.Observation Cmd.UntilFinished 0) retained
         in check "UntilFinished used another wait or requested an implicit notice"
              (answer == finishedStatus && events == [Started False] ++ completionEvents ++ [Presented "job-issued" (Just (completionFor "job-issued"))]))
        [Cmd.observe, Cmd.observeCompletion]
  , testCase "finite completion observation explicitly requests notification" $
      let (answer, events) = runCommands $ do
            retained <- Cmd.start (Cmd.bashCommand "true")
            Cmd.observeCompletion (Cmd.Observation (Cmd.For (Cmd.milliseconds 0)) 0) retained
       in check "finite completion notice was suppressed"
            (answer == Cmd.CommandRunning && events == [Started False, NotificationRequested "job-issued" 0, Presented "job-issued" Nothing])
  , testCase "finite tryObserve preserves command refusal as data" $
      let (answer, events) = runCommands $ do
            retained <- Cmd.lookupJob "cancel-job"
            Cmd.tryObserve (Cmd.For (Cmd.milliseconds 0)) retained
       in check "typed command refusal was thrown or collapsed"
            (answer == Left (Cmd.ObservationCommandError (Cmd.CommandUnavailable "await failed"))
              && events == [Awaited "cancel-job" 0])
  , testCase "UntilFinished tryObserve preserves shared readiness refusal as data" $
      let (answer, events) = runCommands $ do
            retained <- Cmd.lookupJob "unavailable-job"
            Cmd.tryObserve Cmd.UntilFinished retained
       in check "typed readiness refusal was thrown or collapsed"
            (answer == Left (Cmd.ObservationAwaitError (AwaitRejected ReplyResultUnavailable))
              && events == [AwaitRegistered "unavailable-job"])
  , testCase "requests default to silent and preserve explicit notification choice" $
      check "request notification default changed"
        (requestReporting defaultRequestOptions == Silent
          && requestReporting (defaultRequestOptions {requestReporting = NotifyOwner}) == NotifyOwner)
  ]
