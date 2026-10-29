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
import qualified Tidepool.Effects.Core as Core
import Tidepool.Effects.Core (Commands (..))
import Tidepool.Test.Runner

data Event
  = Started Bool
  | Awaited Text Int
  | Rendered Text Core.CommandRenderRequest
  | Detached Text
  | InputSubmitted Text Text
  deriving (Eq, Show)

runCommands :: Eff '[Commands, State.State [Event]] a -> (a, [Event])
runCommands action =
  let (answer, events) = run (State.runState [] (interpret handle action))
   in (answer, reverse events)
  where
    record event = State.modify (event :)
    handle :: Commands a -> Eff '[State.State [Event]] a
    handle request = case request of
      CommandStartWith _ -> record (Started False) >> pure (Right "job-issued")
      CommandBackgroundWith _ -> record (Started True) >> pure (Right "job-background")
      CommandStatusWith _ -> pure (Right Cmd.CommandRunning)
      CommandAwaitWith key milliseconds -> do
        record (Awaited key milliseconds)
        pure $ if key == "cancel-job" then Left (Cmd.CommandUnavailable "await failed")
          else if milliseconds == -1 then Right finishedStatus else Right Cmd.CommandRunning
      CommandRenderWith key view -> do
        record (Rendered key view)
        pure (Right (case view of
          Core.RenderCommandObservation _ _ -> Core.RenderedObservation (Core.CommandObservationView "job-issued" finishedStatus (Just 700000) (Just 90000) 2 False "native bounded display")
          Core.RenderCommandPage stream offset _ -> Core.RenderedPage (Core.CommandPageView key stream offset 27 27 8 90000 10 0 False 8 True 1 False "native bounded page")))
      CommandInputWith key text -> record (InputSubmitted key text) >> pure (Right ())
      CommandFinishInputWith _ _ -> pure (Left (Cmd.CommandInputAcceptedCloseUnconfirmed "EOF not confirmed"))
      CommandCloseInputWith _ -> pure (Right ())
      CommandDetachWith key -> record (Detached key) >> pure (Right ())
      CommandCancelWith _ -> pure (Right ())
      _ -> error "command tools fetched bulk output or issued an unexpected operation"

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
      check "foreground render request changed" (events == [Started False, Rendered "job-issued" (Core.RenderCommandObservation (-1) 1024)])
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
  , testCase "closed facts omit display payload and retain schema" $
      let view = Tools.CommandToolResult nativeFacts "native bounded display"
       in check "display leaked into semantic facts" (toJSON view == toJSON nativeFacts
            && jsonSchema (Proxy :: Proxy Tools.CommandToolResult) == jsonSchema (Proxy :: Proxy Tools.CommandToolFacts)
            && case JSON.fromJSON (toJSON nativeFacts) :: JSON.Result Tools.CommandToolFacts of
                 JSON.Success Tools.ObservedCommand{} -> True
                 _ -> False)
  ] `withTests` (lookupTests ++ observationTests)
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
  [ testCase "dimensional observation preserves zero and each unit on the wire" $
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
  , testCase "completion observation preserves the existing minus-one wire value" $
      let (status, events) = observe Cmd.UntilFinished
      in check "explicit completion wait changed"
        (status == Right finishedStatus && events == [Started False, Awaited "job-issued" (-1)])
  , testCase "scaled duration overflow refuses before any command wait" $
      mapM_ (\duration ->
        let (status, events) = observe (Cmd.For duration)
        in check "overflowed observation was sent or lost its refusal"
          (status == Left (Cmd.CommandInvalid "observation duration exceeds the runtime millisecond range") && events == [Started False]))
        [ Duration.seconds (fromIntegral (maxBound :: Int))
        , Duration.minutes (fromIntegral (maxBound :: Int))
        ]

  ]
  where
    observe wait = runCommands $ do
      retained <- Cmd.start (Cmd.bashCommand "true")
      Cmd.tryObserve wait retained
