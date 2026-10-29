{-# LANGUAGE DataKinds #-}
{-# LANGUAGE GADTs #-}
{-# LANGUAGE OverloadedStrings #-}
{-# LANGUAGE ScopedTypeVariables #-}
{-# LANGUAGE TypeOperators #-}

module Main (main, tests) where

import Control.Monad (unless)
import Control.Monad.Freer (Eff, interpret, run)
import qualified Control.Monad.Freer.State as State
import Data.Char (ord)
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
  = Presented
  | LegacyWait Text
  | Awaited Text Int
  | ReadPage Text Cmd.CommandStream Cmd.CommandPosition
  | Detached Text
  | InputSubmitted Text Text
  | PresenterCalled
  deriving (Eq, Show)

newtype Service = Service [Event]

runCommands :: Eff '[Commands, State.State Service] a -> (a, [Event])
runCommands action =
  let (answer, Service events) = run (State.runState (Service []) (interpret handle action))
   in (answer, reverse events)
  where
    record event = State.modify (\(Service events) -> Service (event : events))
    handle :: Commands a -> Eff '[State.State Service] a
    handle request = case request of
      CommandStartWith _ -> pure (Right "job-immediate")
      CommandBackgroundWith _ -> pure (Right "job-background")
      CommandStatusWith key -> pure (if key == "unknown-job" then Left Cmd.CommandJobNotFound else Right Cmd.CommandRunning)
      CommandAwaitWith key milliseconds -> do
        record (Awaited key milliseconds)
        pure $ if key == "cancel-job"
          then Left (Cmd.CommandUnavailable "await failed")
          else if milliseconds == -1 then Right finishedStatus else Right Cmd.CommandRunning
      CommandAwaitAndNotifyWith _ _ -> pure (Right Cmd.CommandRunning)
      CommandWaitWith key -> record (LegacyWait key) >> pure (Right (Core.CommandObservation (Cmd.CommandResult (Cmd.CommandExited 0) Cmd.CommandClean) (Right largeOutput)))
      CommandPresentWith _ _ -> record Presented
      CommandOutputWith key _ -> pure $ if key == "error-observe-job"
        then Left (Cmd.CommandUnavailable (T.replicate 4000 "λ"))
        else Right largeOutput
      CommandReadWith key stream position -> do
        record (ReadPage key stream position)
        pure $ if key == "error-read-job"
          then Left (Cmd.CommandUnavailable (T.replicate 4000 "λ"))
          else Right (if key == "whole-page-job" then completePage else partialFinishedPage)
      CommandInputWith key text -> record (InputSubmitted key text) >> pure (Right ())
      CommandFinishInputWith _ _ -> pure (Left (Cmd.CommandInputAcceptedCloseUnconfirmed "EOF not confirmed"))
      CommandCloseInputWith _ -> pure (Right ())
      CommandResizeWith _ _ _ -> pure (Right ())
      CommandDetachWith key -> record (Detached key) >> pure (Right ())
      CommandCancelWith _ -> pure (Right ())

finishedStatus :: Cmd.CommandStatus
finishedStatus = Cmd.CommandFinished (Cmd.CommandResult (Cmd.CommandExited 0) Cmd.CommandClean)

largeOutput :: Cmd.CommandOutput
largeOutput =
  let text = T.replicate 3000 "λ\n"
      stdout = Cmd.CommandPage text 0 (utf8Bytes text) 90000 0 0 True False False False
   in Cmd.CommandOutput stdout (page "" True)

partialFinishedPage :: Cmd.CommandPage
partialFinishedPage = Cmd.CommandPage "λ" 0 2 5 0 0 True False False False

completePage :: Cmd.CommandPage
completePage = Cmd.CommandPage "λ" 0 2 2 0 0 True False False False

page :: Text -> Bool -> Cmd.CommandPage
page text finished =
  let bytes = utf8Bytes text
   in Cmd.CommandPage text 0 bytes bytes 0 0 finished False False False

executeInput :: Maybe Int -> Maybe Bool -> Tools.Execute
executeInput wait background =
  Tools.Execute "printf λ" Nothing Nothing Nothing Nothing Nothing wait (Just 1024) Nothing Nothing background

tests :: TestTree
tests =
  let (results, events) = runCommands $ do
        immediate <- Tools.execute (executeInput Nothing Nothing)
        yielded <- Tools.execute (executeInput (Just 0) Nothing)
        background <- Tools.execute (executeInput Nothing (Just True))
        accepted <- Tools.writeInput (Tools.WriteInput "input-job" (Just "λ") (Just True) Nothing (Just 1024))
        repeated <- Tools.writeInput (Tools.WriteInput "observe-job" Nothing Nothing Nothing (Just 1024))
        output <- Tools.readRetained (Tools.ReadOutput "page-job" Nothing Nothing (Just 1024))
        fullOutput <- Tools.readRetained (Tools.ReadOutput "whole-page-job" Nothing Nothing (Just 1024))
        readError <- Tools.readRetained (Tools.ReadOutput "error-read-job" (Just Tools.Stderr) (Just 17) (Just 1024))
        observeError <- Tools.writeInput (Tools.WriteInput "error-observe-job" Nothing Nothing Nothing (Just 1024))
        cancelled <- Tools.cancelRetained (Tools.CancelCommand "cancel-job" Nothing (Just 1024))
        pure (immediate, yielded, background, accepted, repeated, output, fullOutput, readError, observeError, cancelled)
      (immediate, yielded, background, accepted, repeated, output, fullOutput, readError, observeError, cancelled) = results
      (uncroppedPrefix, _) = runCommands $
        Tools.execute (Tools.Execute "printf λ" Nothing Nothing Nothing Nothing Nothing Nothing (Just 32768) Nothing Nothing Nothing)
      noPresented = not (any isPresentation events)
      immediateUsesStatusOnlyWait = Awaited "job-immediate" (-1) `elem` events && not (any isLegacyWait events)
      yieldedKeepsTimedWait = Awaited "job-immediate" 0 `elem` events
      initialReferences =
        "session_id: job-immediate" `T.isInfixOf` Tools.presentation immediate
          && not ("retained as" `T.isInfixOf` Tools.presentation immediate)
          && "session_id: job-background" `T.isInfixOf` Tools.presentation background
      repeatedOmitsIntro = not ("session_id:" `T.isInfixOf` Tools.presentation repeated)
      boundedUnicode = all ((<= 1024) . utf8Bytes . Tools.presentation) [immediate, yielded, background, accepted, repeated, output, fullOutput, readError, observeError, cancelled]
      exactInputReceipt = case Tools.facts accepted of
        Tools.InputReceipt _ Tools.Acknowledged bytes Tools.UnconfirmedEof -> bytes == 2
        _ -> False
      receiptWire = case JSON.fromJSON (toJSON (Tools.facts accepted)) of
        JSON.Success (Tools.InputReceipt _ Tools.Acknowledged bytes Tools.UnconfirmedEof) -> bytes == 2
        _ -> False
      resultWireOmitsPresentation = toJSON accepted == toJSON (Tools.facts accepted)
      schemaMatches = jsonSchema (Proxy :: Proxy Tools.CommandToolResult) == jsonSchema (Proxy :: Proxy Tools.CommandToolFacts)
      pageFacts = case Tools.facts output of
        Tools.OutputPage {Tools.stream = Tools.OutputStdout, Tools.start_offset = 0,
          Tools.end_offset = 2, Tools.next_offset = 2, Tools.available_end = 5,
          Tools.finished = True, Tools.lost_bytes = 0, Tools.lossy = False,
          Tools.payload_lines = 1, Tools.complete = False} -> True
        _ -> False
      completePageFacts = case Tools.facts fullOutput of
        Tools.OutputPage {Tools.stream = Tools.OutputStdout, Tools.start_offset = 0,
          Tools.end_offset = 2, Tools.next_offset = 2, Tools.available_end = 2,
          Tools.finished = True, Tools.lost_bytes = 0, Tools.lossy = False,
          Tools.payload_lines = 1, Tools.complete = True} -> True
        _ -> False
      pageTextHasState =
        "captured bytes 0..2 · retained from 0 through 5 · more available" `T.isInfixOf` Tools.presentation output
          && "next_offset: 2" `T.isInfixOf` Tools.presentation output
          && not ("lost 0 bytes" `T.isInfixOf` Tools.presentation output)
          && not ("lossy UTF-8" `T.isInfixOf` Tools.presentation output)
          && not ("next_offset:" `T.isInfixOf` Tools.presentation fullOutput)
      acceptedCancelDespiteAwaitError = case Tools.facts cancelled of
        Tools.Cancellation _ Tools.Accepted Nothing Nothing Nothing Nothing -> "could not be confirmed" `T.isInfixOf` Tools.presentation cancelled
        _ -> False
      readErrorKeepsRecovery = case Tools.facts readError of
        Tools.Rejected Tools.OpReadOutput (Just "error-read-job") _ Tools.NoSideEffect ->
          "[error detail shortened]" `T.isInfixOf` Tools.presentation readError
            && "read_output(session_id=\"error-read-job\", stream=\"Stderr\", offset=17)" `T.isInfixOf` Tools.presentation readError
        _ -> False
      observeErrorKeepsRecovery = case Tools.facts observeError of
        Tools.ObservedCommand {Tools.complete = False} ->
          "[error detail shortened]" `T.isInfixOf` Tools.presentation observeError
            && "read_output(session_id=\"error-observe-job\", stream=\"Stdout\", offset=0)" `T.isInfixOf` Tools.presentation observeError
        _ -> False
      largeResultIncomplete = case Tools.facts immediate of
        Tools.ObservedCommand {Tools.complete = False, Tools.payload_lines = visibleLines} ->
          visibleLines > 0
            && visibleLines < 3000
            && "stdout · bytes 0..9000 of 90000 · more available" `T.isInfixOf` Tools.presentation immediate
            && "read_output(session_id=\"job-immediate\", stream=\"Stdout\", offset=0)" `T.isInfixOf` Tools.presentation immediate
        _ -> False
      uncroppedPrefixIncomplete = case Tools.facts uncroppedPrefix of
        Tools.ObservedCommand {Tools.complete = False, Tools.payload_lines = 3000} ->
          not ("[payload clipped" `T.isInfixOf` Tools.presentation uncroppedPrefix)
            && "stream=\"Stdout\", offset=9000" `T.isInfixOf` Tools.presentation uncroppedPrefix
        _ -> False
  in testGroup "command tool receipt contract" $
    [ testCase "named command routes never request host presentation" $
        check "named command routes never request host presentation" noPresented
    , testCase "immediate command blocks through status-only wait without capturing output" $
        check "immediate command blocks through status-only wait without capturing output" immediateUsesStatusOnlyWait
    , testCase "timed observation preserves its requested wait" $
        check "timed observation preserves its requested wait" yieldedKeepsTimedWait
    , testCase "new command receipts introduce their session without an automatic binding" $
        check "new command receipts introduce their session without an automatic binding" initialReferences
    , testCase "later observation omits repeated session introduction" $
        check "later observation omits repeated session introduction" repeatedOmitsIntro
    , testCase "all returned text fits max_output_bytes in UTF-8 bytes" $
        check "all returned text fits max_output_bytes in UTF-8 bytes" boundedUnicode
    , testCase "accepted input with unconfirmed EOF remains acknowledged" $
        check "accepted input with unconfirmed EOF remains acknowledged" exactInputReceipt
    , testCase "closed facts round-trip without the presentation payload" $
        check "closed facts round-trip without the presentation payload" (receiptWire && resultWireOmitsPresentation && schemaMatches)
    , testCase "finished partial read is distinct from complete stream EOF" $
        check "finished partial read is distinct from complete stream EOF" (pageFacts && pageTextHasState && completePageFacts)
    , testCase "accepted cancellation survives a failed follow-up await" $
        check "accepted cancellation survives a failed follow-up await" acceptedCancelDespiteAwaitError
    , testCase "long output-read failure retains its bounded recovery pointer" $
        check "long output-read failure retains its bounded recovery pointer" readErrorKeepsRecovery
    , testCase "long observation failure retains its bounded recovery pointer" $
        check "long observation failure retains its bounded recovery pointer" observeErrorKeepsRecovery
    , testCase "capped output from a larger finished stream remains incomplete with recovery" $
        check ("capped output from a larger finished stream remains incomplete with recovery: " <> T.unpack (Tools.presentation immediate)) largeResultIncomplete
    , testCase "fetched prefix within the display budget remains incomplete" $
        check "fetched prefix within the display budget remains incomplete" uncroppedPrefixIncomplete
    , testCase "yield route detaches a still-running job" $
        check "yield route detaches a still-running job" (Detached "job-immediate" `elem` events)
    ] ++ lookupTests ++ observationTests ++ presenterTests
  where
    isPresentation Presented = True
    isPresentation _ = False
    isLegacyWait (LegacyWait _) = True
    isLegacyWait _ = False

check :: String -> Bool -> IO ()
check label condition = unless condition (ioError (userError ("failed: " <> label)))

utf8Bytes :: Text -> Int
utf8Bytes = T.foldl' (\bytes character -> bytes + width character) 0
  where
    width character
      | ord character < 0x80 = 1
      | ord character < 0x800 = 2
      | ord character < 0x10000 = 3
      | otherwise = 4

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
          (events == [Awaited "job-immediate" milliseconds]))
        [ (Duration.milliseconds 0, 0)
        , (Duration.milliseconds 250, 250)
        , (Duration.seconds 1, 1000)
        , (Duration.minutes 1, 60000)
        , (Duration.milliseconds (fromIntegral (maxBound :: Int)), maxBound)
        ]
  , testCase "completion observation preserves the existing minus-one wire value" $
      let (status, events) = observe Cmd.UntilFinished
      in check "explicit completion wait changed"
        (status == Right finishedStatus && events == [Awaited "job-immediate" (-1)])
  , testCase "scaled duration overflow refuses before any command wait" $
      mapM_ (\duration ->
        let (status, events) = observe (Cmd.For duration)
        in check "overflowed observation was sent or lost its refusal"
          (status == Left (Cmd.CommandInvalid "observation duration exceeds the runtime millisecond range") && null events))
        [ Duration.seconds (fromIntegral (maxBound :: Int))
        , Duration.minutes (fromIntegral (maxBound :: Int))
        ]
  , testCase "observation retains a zero output remainder" $
      let ((status, budget), events) = runCommands $ do
            retained <- Cmd.start (Cmd.bashCommand "true")
            Cmd.observeWith (Cmd.Observation (Cmd.For (Cmd.milliseconds 0)) 0) retained
              (pure . Cmd.presentedByteBudget)
      in check "zero metadata remainder changed"
        (status == Cmd.CommandRunning && budget == 0 && events == [Awaited "job-immediate" 0])
  ]
  where
    observe wait = runCommands $ do
      retained <- Cmd.start (Cmd.bashCommand "true")
      Cmd.tryObserve wait retained

main :: IO ()
main = runTests tests


presenterTests :: [TestTree]
presenterTests =
  [ testCase "accepted input bypasses a refusing optional presenter" $
      let (result, events) = runCommands $
            Tools.writeInputWith refusingPresenter
              (Tools.WriteInput "input-job" (Just "λ") Nothing (Just 0) (Just 1024))
          acknowledged = case Tools.facts result of
            Tools.InputReceipt "input-job" Tools.Acknowledged 2 Tools.NotRequested -> True
            _ -> False
       in check "accepted input must acknowledge exactly one write without presentation"
            (acknowledged && events == [InputSubmitted "input-job" "λ"])
  , testCase "empty input polling preserves an optional presenter refusal" $
      let (result, events) = runCommands $
            Tools.writeInputWith refusingPresenter
              (Tools.WriteInput "input-job" Nothing Nothing (Just 0) (Just 1024))
          refused = case Tools.facts result of
            Tools.Rejected Tools.OpWriteStdin (Just "input-job") "presenter refused" Tools.NoSideEffect -> True
            _ -> False
       in check "polling must preserve the presenter refusal without submitting input"
            (refused && Tools.presentation result == "presenter refused" && events == [PresenterCalled])
  ]
  where
    refusingPresenter :: Tools.ObservationPresenter '[Commands, State.State Service]
    refusingPresenter _ _ _ _ _ = do
      State.modify (\(Service events) -> Service (PresenterCalled : events))
      pure (Tools.CommandToolResult
        (Tools.Rejected Tools.OpWriteStdin (Just "input-job") "presenter refused" Tools.NoSideEffect)
        "presenter refused")
