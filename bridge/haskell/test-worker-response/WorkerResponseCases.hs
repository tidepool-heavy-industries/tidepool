{-# LANGUAGE ScopedTypeVariables #-}

module WorkerResponseCases where

import Foreign (Ptr, allocaArray, allocaBytes, peekElemOff, poke, peek, with)
import Foreign.C.Error (eBADF, errnoToIOError)
import Foreign.C (CInt(..), CUInt(..), CUShort, throwErrnoIfMinus1, throwErrnoIfMinus1_)
import System.Posix.IO (FdOption(CloseOnExec), closeFd, fdToHandle, setFdOption)
import System.Posix.Types (Fd(..))
import Tidepool.Logging (compilerDiagnostic)
import Tidepool.CompilerExecution (withCompilerExecutor, serialCompilerExecutionGrant, runCompilerTasks)

import Control.Exception (AsyncException(..), IOException, SomeException, bracket, catch, finally, throwIO, try)
import Control.Monad (unless, void, forM_, replicateM, when)
import Control.Concurrent (ThreadId, MVar, forkFinally, killThread, newEmptyMVar, putMVar, takeMVar, readMVar, tryTakeMVar, threadDelay)
import Tidepool.DependencyPlan (sourceDependencyQuery, nativeDependencyQuery, exchangeSourceDependencies, exchangeNativeDependencies)
import Data.Bits ((.|.), shiftL, shiftR)
import qualified Data.ByteString as BS
import qualified Data.ByteString.Char8 as BSC
import Data.Word (Word8, Word32, Word64)
import Data.List (intercalate, isPrefixOf, isInfixOf, sort, stripPrefix)
import Data.IORef (newIORef, readIORef, writeIORef, atomicModifyIORef')
import System.Directory (createDirectory, doesFileExist, getTemporaryDirectory, listDirectory, removeFile, removeDirectoryRecursive)
import System.Environment (lookupEnv, getEnvironment, setEnv)
import System.Exit (ExitCode(..))
import System.IO (Handle, hClose, hFlush, openTempFile, stdin, stdout, stderr)
import System.Process (ProcessHandle, CreateProcess(..), StdStream(..), createProcess, getPid, proc, terminateProcess, waitForProcess, readProcessWithExitCode, withCreateProcess)
import System.IO.Error (ioeGetErrorType, isFullError)
import System.Timeout (timeout)
import System.Posix.Files (setFileMode, createSymbolicLink)
import GHC.Conc (getNumCapabilities, ThreadStatus(..), BlockReason(..), threadStatus)
import GHC.Clock (getMonotonicTimeNSec)
import Tidepool.CompilerRequest (withBoundCompilerRequest, compileCheckedRequest, CheckedCompilationTarget(..))
import Tidepool.DiagJson (Diag(..), DiagSeverity(..), SourceRejection(..))
import Tidepool.ExtractRequest
  ( AdmittedWorkerRequest, admitWorkerRequest, WorkerRequest, workerRequestFromArgv, workerArgv, RequestField(..)
  , EnsureExactInputsOutcome(..), ExactInputsRejection(..), WorldResidency(..)
  , WorldAcquisitionMiss(..), encodeEnsureExactInputsOutcomeWithin )
import Tidepool.GhcPipeline
  ( withResidentCompilerScopes, CompilePurpose(GeneralCompile) )
import System.Posix.Resource
  ( Resource(..), ResourceLimit(..), ResourceLimits(..), getResourceLimit, setResourceLimit )
import GHC.IO.Handle (hDuplicate)
import Tidepool.WorkerServer (WorkerResponse(..), runWorkerLoop, runConcurrentWorkerLoop, NativeDemandReply(..), exchangeNativeDemand, requireNativeDemandOwner, borrowSourceDemand, exchangeSourceDemand)
import Tidepool.RequestCompletion
  ( captureCompletion, flattenCompletion, finishCompletion, withCompletionRelease
  , CleanupStage(ExecutorStop), RequestReleaseFailure )

limit :: Int
limit = 16777216

successReport :: BS.ByteString
successReport = BSC.pack "{\"version\":2,\"outcome\":\"success\",\"diagnostics\":[]}\n"

captureHead, captureTail, oversizedStderr :: BS.ByteString
captureHead = "distinctive-capture-head\n"
captureTail = "\ndistinctive-capture-tail"
oversizedStderr = captureHead <> BS.replicate (limit + 1) 101 <> captureTail

workerChild :: Bool -> FilePath -> IO ()
workerChild oneFreeFd scratch = do
  stale <- newIORef Nothing
  setEnv "TMPDIR" scratch
  if oneFreeFd
    then do
      first <- newIORef True
      runWorkerLoop $ \transaction -> do
        limited <- atomicModifyIORef' first (\isFirst -> (False, isFirst))
        if limited
          then withOneFreeFd (transaction (handler stale) `catch` catchResourceExhaustion)
          else transaction (handler stale) `catch` catchThreadKilled
    else runWorkerLoop (\transaction -> transaction (handler stale) `catch` catchThreadKilled)
  where
    handler stale _ native _ payload = captureCompletion $ do
      case payload of
        "source-concurrent" -> do
          exchange <- maybe (fail "missing SOURCE exchange") pure native
          borrowed <- borrowSourceDemand exchange 3
          writeIORef stale (Just borrowed)
          -- Original API stays handler-only, even with a live SOURCE borrow.
          direct <- childResult (exchangeNativeDemand exchange 3 "foreign-thread")
          expectFailure "NativeDemandWrongThread" direct
          jobs <- mapM (startChild . exchangeSourceDemand borrowed . sourcePayload) ["left","right","left"]
          forM_ jobs $ \(_,done) -> takeMVar done >>= either throwIO (\reply ->
            unless (case reply of NativeResolved body -> body == "observed"; _ -> False)
              (fail "concurrent SOURCE reply changed"))
          actual <- exchangeSourceDependencies borrowed (sourceDependencyQuery [])
          unless (null actual) (fail "empty actual SOURCE query acquired rows")
        "source-stale" -> do
          old <- readIORef stale >>= maybe (fail "missing retained SOURCE borrow") pure
          childResult (exchangeSourceDemand old (sourcePayload "stale")) >>= expectFailure "NativeDemandClosed"
          exchange <- maybe (fail "missing next SOURCE exchange") pure native
          borrowed <- borrowSourceDemand exchange 4
          newer <- borrowSourceDemand exchange 5
          childResult (exchangeSourceDemand borrowed (sourcePayload "old-stage")) >>= expectFailure "NativeDemandClosed"
          _ <- exchangeSourceDemand newer (sourcePayload "current")
          pure ()
        "source-kind" -> do
          exchange <- maybe (fail "missing SOURCE kind exchange") pure native
          _ <- exchangeNativeDependencies exchange 0 (nativeDependencyQuery [])
          -- Echo the real native encoder back as a body, then try it through
          -- the borrowed SOURCE edge. No duplicate native query may be sent.
          encoded <- exchangeNativeDemand exchange 0 "request-native-encoding"
          bytes <- case encoded of NativeResolved body -> pure body; _ -> fail "missing native encoding"
          borrowed <- borrowSourceDemand exchange 0
          childResult (exchangeSourceDemand borrowed bytes) >>= expectFailure "SOURCE borrow requires"
          pure ()
        "source-semantic" -> do
          exchange <- maybe (fail "missing semantic SOURCE exchange") pure native
          borrowed <- borrowSourceDemand exchange 0
          childResult (exchangeSourceDependencies borrowed (sourceDependencyQuery [])) >>= expectFailure "NativeReplyCorrupt"
          actual <- exchangeSourceDependencies borrowed (sourceDependencyQuery [])
          unless (null actual) (fail "corrupt semantic reply acquired rows")
        "source-refusal" -> do
          exchange <- maybe (fail "missing refusing SOURCE exchange") pure native
          old <- borrowSourceDemand exchange 2
          borrowed <- borrowSourceDemand exchange 3
          writeIORef stale (Just borrowed)
          (_,firstDone) <- startChild (exchangeSourceDependencies borrowed (sourceDependencyQuery []))
          awaitFile (scratch ++ "/refusal-frame")
          (valid,validDone) <- startChild (exchangeSourceDependencies borrowed (sourceDependencyQuery []))
          (invalid,invalidDone) <- startChild (exchangeSourceDemand old (sourcePayload "stale"))
          awaitGateWait valid
          awaitGateWait invalid
          writeFile (scratch ++ "/refusal-waiters") "ready"
          forM_ [firstDone,validDone] $ \done ->
            takeMVar done >>= expectFailure "NativeDemandRejected OriginalUnavailable \"first-diagnostic\""
          takeMVar invalidDone >>= expectFailure "NativeDemandClosed"
          wrongOwner <- try (requireNativeDemandOwner exchange
            (BS.replicate 32 9) (BS.replicate 32 3) (BS.replicate 32 4))
          expectFailure "native demand owner differs from admitted World inputs" wrongOwner
          childResult (exchangeNativeDemand exchange 3 "foreign") >>= expectFailure "NativeDemandWrongThread"
          childResult (exchangeSourceDemand borrowed (dependencyPacket "TPDEPENDENCYQUERY1" 1))
            >>= expectFailure "SOURCE borrow requires"
          regressed <- try (exchangeNativeDemand exchange 2 "regressed")
          expectFailure "native demand stage regressed" regressed
          regressedBorrow <- try (borrowSourceDemand exchange 2)
          expectFailure "SOURCE borrow stage regressed" regressedBorrow
          -- A replay neither reserves another round nor consumes wire budget.
          forM_ [1 :: Int,2] $ \_ -> do
            reply <- exchangeNativeDemand exchange 5 (BS.replicate limit 114)
            unless (case reply of NativeRefused bytes -> bytes == firstRefusal; _ -> False)
              (fail "handler replay lost first opaque refusal")
          replayRegressed <- try (exchangeNativeDemand exchange 4 "regressed-after-replay")
          expectFailure "native demand stage regressed" replayRegressed
          childResult (exchangeSourceDemand borrowed (sourcePayload "old-demand-stage"))
            >>= expectFailure "native demand stage regressed"
          newer <- borrowSourceDemand exchange 5
          childResult (exchangeSourceDemand borrowed (sourcePayload "old-borrow-stage"))
            >>= expectFailure "NativeDemandClosed"
          childResult (exchangeSourceDependencies newer (sourceDependencyQuery []))
            >>= expectFailure "NativeDemandRejected OriginalUnavailable \"first-diagnostic\""
          _ <- exchangeNativeDependencies exchange 5 (nativeDependencyQuery [])
          fail "refusal unexpectedly resolved"
        "refusal-malformed" -> do
          exchange <- maybe (fail "missing malformed refusal exchange") pure native
          borrowed <- borrowSourceDemand exchange 0
          forM_ [1 :: Int,2] $ \_ ->
            childResult (exchangeSourceDependencies borrowed (sourceDependencyQuery [])) >>= expectFailure "NativeReplyCorrupt"
          fail "malformed refusal retained"
        mode | mode `elem` ["refusal-error","refusal-returned-error","refusal-warning","refusal-swallowed","refusal-render-failure"] -> do
          exchange <- maybe (fail "missing terminal refusal exchange") pure native
          _ <- exchangeNativeDemand exchange 0 "terminal-refusal"
          when (mode == "refusal-error") (throwIO (SourceRejection "typed-source-rejection"))
          when (mode == "refusal-render-failure") (BS.hPut stdout (BS.replicate limit 111))
        "diagnostic-error" -> pure ()
        "diagnostic-warning" -> pure ()
        "source-cancel" -> do
          exchange <- maybe (fail "missing cancellation SOURCE exchange") pure native
          borrowed <- borrowSourceDemand exchange 0
          (active,activeDone) <- startChild (exchangeSourceDemand borrowed (sourcePayload "blocked-read"))
          -- Parent creates this only after observing the entire first frame.
          let awaitTrigger = do
                ready <- doesFileExist (scratch ++ "/cancel-source")
                unless ready (threadDelay 1000 >> awaitTrigger)
          awaitTrigger
          (waiting,waitingDone) <- startChild (exchangeSourceDemand borrowed (sourcePayload "blocked-gate"))
          blocked <- timeout 1000000 (awaitGateWait waiting)
          unless (blocked == Just ()) (fail "SOURCE gate waiter never blocked on its actual gate")
          killThread waiting
          takeMVar waitingDone >>= expectFailure "thread killed"
          killThread active
          takeMVar activeDone >>= expectFailure "thread killed"
          childResult (exchangeSourceDemand borrowed (sourcePayload "after-cancel")) >>= expectFailure "NativeDemandClosed"
          removeFile (scratch ++ "/cancel-source")
        "source-partial" -> do
          exchange <- maybe (fail "missing partial SOURCE exchange") pure native
          borrowed <- borrowSourceDemand exchange 0
          childResult (exchangeSourceDemand borrowed (sourcePayload "partial")) >>= expectFailure "truncated frame"
          childResult (exchangeSourceDemand borrowed (sourcePayload "after-partial")) >>= expectFailure "NativeDemandClosed"
        "native-exchange" -> do
          exchange <- maybe (fail "exchange-capable request lost its active channel") pure native
          requireNativeDemandOwner exchange (BS.replicate 32 2) (BS.replicate 32 3) (BS.replicate 32 4)
          first <- exchangeNativeDemand exchange 3 "first-root"
          unless (case first of NativeResolved bytes -> bytes == "first-product"; _ -> False)
            (fail "first native exchange returned another product")
          second <- exchangeNativeDemand exchange 4 "second-root"
          unless (case second of NativeResolved bytes -> bytes == "second-product"; _ -> False)
            (fail "second native exchange returned another product")
        "native-budget" -> do
          exchange <- maybe (fail "native budget lost its active channel") pure native
          _ <- exchangeNativeDemand exchange 0 "small"
          pure ()
        "native-capture-budget" -> do
          exchange <- maybe (fail "capture budget lost its active channel") pure native
          _ <- exchangeNativeDemand exchange 0 "small"
          BS.hPut stderr oversizedStderr
        "native-refusal" -> do
          exchange <- maybe (fail "native refusal lost its active channel") pure native
          reply <- exchangeNativeDemand exchange 0 "refused-root"
          case reply of
            NativeRefused bytes | bytes == "actual-semantic-refusal" -> fail "actual native semantic refusal"
            _ -> fail "native semantic refusal became successful resolution"
        "source-free" -> BSC.hPutStr stdout "captured-control-debug"
        "source-free-rejected" -> pure ()
        "source-free-capture-overflow" -> BS.hPut stderr oversizedStderr
        "capture-primary-overflow" -> do
          BS.hPut stderr oversizedStderr
          throwIO (SourceRejection "distinctive-primary-capture-failure")
        "capture-overlap" -> do
          BS.hPut stdout (BS.replicate (limit + 1) 111)
          BS.hPut stderr ("single-overlap-marker" <> BS.pack [255,254])
        "capture-changing" -> do
          names <- listDirectory scratch
          path <- case [scratch ++ "/" ++ name | name <- names, "tidepool-worker-stderr" `isPrefixOf` name] of
            [value] -> pure value
            _ -> fail "changing capture lost its actual stderr file"
          removeFile path
          -- A proc file reports length zero while yielding bytes. This enters
          -- the real growth-sentinel refusal without racing an append thread.
          createSymbolicLink "/proc/self/comm" path
        "source-free-unbounded-reference" -> pure ()
        "source-free-capture-failure" -> removeCaptureFiles scratch
        "source-free-rejected-capture-failure" -> removeCaptureFiles scratch
        "stdout-overflow" -> BS.hPut stdout (BS.replicate (limit + 1) 111)
        "exact-aggregate" -> do
          BS.hPut stdout (BS.replicate (limit `div` 2) 111)
          BS.hPut stderr (BS.replicate (limit - limit `div` 2 - BS.length successReport) 101)
        "aggregate-overflow" -> do
          BS.hPut stdout (BS.replicate (limit `div` 2) 111)
          BS.hPut stderr (BS.replicate (limit - limit `div` 2 - BS.length successReport + 1) 101)
        "throw" -> do
          BSC.hPutStr stdout "before-async-exception"
          BSC.hPutStr stderr "before-async-exception"
          throwIO ThreadKilled
        "next-request" -> BSC.hPutStr stdout "complete-next-request"
        _ -> fail "unexpected capture fixture request"
      pure $ case payload of
        "diagnostic-error" -> DiagnosticResponse [Diag Nothing DiagError "typed-diagnostic-error"]
        "diagnostic-warning" -> DiagnosticResponse [Diag Nothing DiagWarning "typed-diagnostic-warning"]
        "refusal-returned-error" -> DiagnosticResponse [Diag Nothing DiagError "typed-diagnostic-error"]
        "refusal-warning" -> DiagnosticResponse [Diag Nothing DiagWarning "typed-diagnostic-warning"]
        "source-free" -> ExactInputsResponse (ExactInputsNeedsAcquisition (replicate 64 'a') WorldNotResidentOnThisWorker)
        "source-free-rejected" -> ExactInputsResponse (ExactInputsRejected AcquisitionRejected)
        "source-free-capture-overflow" -> ExactInputsResponse (ExactInputsReady (replicate 64 'a') (replicate 64 '1' ++ ".7") WorldRetainedAtAdmission)
        "native-capture-budget" -> ExactInputsResponse (ExactInputsReady (replicate 64 'a') (replicate 64 '1' ++ ".7") WorldRetainedAtAdmission)
        "capture-changing" -> ExactInputsResponse (ExactInputsReady (replicate 64 'a') (replicate 64 '1' ++ ".7") WorldRetainedAtAdmission)
        "source-free-unbounded-reference" -> ExactInputsResponse (ExactInputsReady (replicate 64 'a') (repeat 'x') WorldRetainedAtAdmission)
        "source-free-capture-failure" -> ExactInputsResponse (ExactInputsReady (replicate 64 'a') (replicate 64 '1' ++ ".7") WorldRetainedAtAdmission)
        "source-free-rejected-capture-failure" -> ExactInputsResponse (ExactInputsRejected AcquisitionRejected)
        _ -> DiagnosticResponse []

awaitFile :: FilePath -> IO ()
awaitFile path = do
  present <- doesFileExist path
  unless present (threadDelay 1000 >> awaitFile path)

firstRefusal :: BS.ByteString
firstRefusal = BS.singleton 0x83 <> cborText "TPNATIVEREFUSAL1" <> BS.singleton 1 <> cborText "first-diagnostic"

-- Protocol fixtures use semantically inert payloads for transport scheduling;
-- actual DependencyPlan encoders are checked independently in the same run.
sourcePayload :: BS.ByteString -> BS.ByteString
sourcePayload label = BS.singleton 0x83 <> cborText "TPDEPENDENCYQUERY1" <> BS.singleton 0 <> cborText label

-- Fixed short test strings form an independent wire oracle, not a second
-- production dependency codec.
cborText :: BS.ByteString -> BS.ByteString
cborText body
  | BS.length body < 24 = BS.singleton (0x60 + fromIntegral (BS.length body)) <> body
  | otherwise = error "SOURCE protocol fixture text is no longer short"

awaitGateWait :: ThreadId -> IO ()
awaitGateWait thread = threadStatus thread >>= \status -> case status of
  ThreadBlocked BlockedOnMVar -> pure ()
  ThreadFinished -> fail "SOURCE gate waiter finished before cancellation"
  ThreadDied -> fail "SOURCE gate waiter died before cancellation"
  _ -> threadDelay 1000 >> awaitGateWait thread

startChild :: IO a -> IO (ThreadId, MVar (Either SomeException a))
startChild action = do
  done <- newEmptyMVar
  thread <- forkFinally action (putMVar done)
  pure (thread,done)

childResult :: IO a -> IO (Either SomeException a)
childResult action = startChild action >>= takeMVar . snd

expectFailure :: String -> Either SomeException a -> IO ()
expectFailure expected result = case result of
  Left failure | expected `isInfixOf` show failure -> pure ()
  Left failure -> fail ("unexpected child failure: " ++ show failure)
  Right _ -> fail ("child unexpectedly succeeded: " ++ expected)

checkResponseProgress :: FilePath -> IO ()
checkResponseProgress scratch = do
  executable <- lookupEnv "TIDEPOOL_TEST_WORKER_RESPONSE_CHILD" >>= maybe
    (fail "missing declared worker-response child executable") pure
  inherited <- getEnvironment
  forM_ ["off", "debug"] $ \level -> do
    let child = (proc executable ["--worker",scratch])
          { std_in = CreatePipe, std_out = CreatePipe, std_err = CreatePipe
          , env = Just (("TIDEPOOL_LOG",level) : filter ((/= "TIDEPOOL_LOG") . fst) inherited) }
    withCreateProcess child $ \incoming outgoing errors process -> do
      input <- maybe (fail "missing worker stdin") pure incoming
      output <- maybe (fail "missing worker stdout") pure outgoing
      diagnostics <- maybe (fail "missing worker stderr") pure errors
      pid <- getPid process >>= maybe (fail "missing worker pid") pure
      let ack command = do
            BS.hPut input (BS.singleton command)
            hFlush input
            exact output 1 >>= \reply -> unless (reply == BS.singleton 1) (fail "worker lost BEGIN/END")
          isProgress = isInfixOf "\"target\":\"worker_response\""
          next = do
            row <- BSC.unpack <$> BSC.hGetLine diagnostics
            if isProgress row then pure row else next
          expect :: String -> String -> [Int] -> IO ()
          expect owner event bytes = when (level == "debug") $ do
            row <- next
            let fields = ["\"event\":\"" ++ event ++ "\"", "\"worker_pid\":" ++ show pid ++ ",", owner]
                  ++ ["\"frame_bytes\":" ++ show size ++ "}" | size <- bytes]
            unless (all (\field -> field `isInfixOf` row) fields) (fail ("unexpected worker response progress " ++ row))
          first = "\"transaction_ordinal\":1,\"request_ordinal\":1"
          second = "\"transaction_ordinal\":1,\"request_ordinal\":2"
          terminal = "\"transaction_ordinal\":2,\"request_ordinal\":1"
          after owner size = forM_ ["put_returned","flush_returned"] $ \event -> expect owner event [size]
          small owner tag = do
            let size = 12 + tag + BS.length successReport + BS.length "complete-next-request"
            expect owner "encode_started" []
            expect owner "encoded" [size]
            after owner size
          ordinary code out err = unless (code == 0 && out == successReport && err == "complete-next-request")
            (fail "worker progress entered the response payload")
      completed <- timeout 10000000 $ do
        ack 1
        -- The aggregate exceeds the capacity of the pipe. Require both
        -- early observations before reading even the response header.
        BS.hPut input (BS.singleton 1 <> frame "." <> frame "exact-aggregate")
        hFlush input
        expect first "encode_started" []
        expect first "encoded" [limit + 12]
        code <- word32 <$> exact output 4
        out <- readFrame output
        err <- readFrame output
        unless (code == 0 && out == successReport && BS.length out + BS.length err == limit)
          (fail "response progress changed the bounded frame")
        after first (limit + 12)
        beginSource input "next-request"
        exact output 1 >>= \tag -> unless (tag == BS.singleton 0) (fail "lost native terminal tag")
        readResponse output ordinary
        small second 1
        ack 0
        ack 1
        forRequest input output "next-request" ordinary
        small terminal 0
        ack 0
        hClose input
        trailing <- lines . BSC.unpack <$> BS.hGetContents diagnostics
        when (any isProgress trailing) (fail "unexpected extra or disabled response progress")
        waitForProcess process >>= \status -> unless (status == ExitSuccess) (fail "response worker failed")
      maybe (fail "response progress was unavailable while the output pipe was blocked") pure completed

checkTransactionGcDiagnostic :: FilePath -> IO ()
checkTransactionGcDiagnostic scratch = do
  executable <- lookupEnv "TIDEPOOL_TEST_WORKER_RESPONSE_CHILD" >>= maybe
    (fail "missing declared worker-response child executable") pure
  inherited <- getEnvironment
  let run selected orderly = bracket
        (createProcess (proc executable ["--worker", scratch, "+RTS", "-T", "-RTS"])
          { std_in = CreatePipe, std_out = CreatePipe, std_err = CreatePipe
          , env = Just (("TIDEPOOL_TRANSACTION_GC_DIAGNOSTIC", selected)
              : filter ((/= "TIDEPOOL_TRANSACTION_GC_DIAGNOSTIC") . fst) inherited) })
        (\(_, _, _, child) -> terminateProcess child >> void (waitForProcess child)) $
        \(inputHandle, outputHandle, errorHandle, child) -> do
          input <- maybe (fail "missing worker stdin") pure inputHandle
          output <- maybe (fail "missing worker stdout") pure outputHandle
          diagnostics <- maybe (fail "missing worker stderr") pure errorHandle
          BS.hPut input (BS.singleton 1)
          hFlush input
          begun <- exact output 1
          unless (begun == BS.singleton 1) (fail "diagnostic worker did not begin transaction")
          if orderly then do
            forRequest input output "source-free-rejected" $ \code out _ ->
              unless (code == 0
                  && Just out == encodeEnsureExactInputsOutcomeWithin (toInteger limit)
                    (ExactInputsRejected AcquisitionRejected))
                (fail "diagnostic control lost its typed refusal")
            BS.hPut input (BS.singleton 0)
            hFlush input
            ended <- exact output 1
            unless (ended == BS.singleton 1) (fail "diagnostic worker did not acknowledge END")
          else do
            BS.hPut input (BS.singleton 255)
            hFlush input
          hClose input
          status <- waitForProcess child
          linesOut <- lines . BSC.unpack <$> BS.hGetContents diagnostics
          unless ((status == ExitSuccess) == orderly)
            (fail "diagnostic worker had the wrong settlement outcome")
          pure (filter ("tidepool-transaction-gc-v1 " `isPrefixOf`) linesOut)
      counter name row = case [value | word <- words row, Just value <- [stripPrefix (name ++ "=") word]] of
        [value] -> pure (read value :: Integer)
        _ -> fail ("missing transaction GC counter " ++ name)
  disabled <- run "0" True
  unless (null disabled) (fail "transaction GC diagnostic was enabled by default")
  interrupted <- run "1" False
  unless (null interrupted) (fail "interrupted transaction ran the GC diagnostic")
  enabled <- run "1" True
  case enabled of
    [row] -> do
      unless (" transaction_ordinal=1 boundary=orderly_end " `isInfixOf` row)
        (fail "transaction GC diagnostic lost its orderly END correlation")
      unless (" rts=enabled gc=forced_major " `isInfixOf` row)
        (fail "transaction GC diagnostic did not run with enabled RTS statistics")
      before <- counter "major_gcs_before" row
      after <- counter "major_gcs_after" row
      unless (after > before) (fail "transaction GC diagnostic did not force a major collection")
    _ -> fail "opt-in transaction GC diagnostic did not emit exactly one row"

check :: FilePath -> IO ()
check scratch = do
  executable <- lookupEnv "TIDEPOOL_TEST_WORKER_RESPONSE_CHILD" >>= maybe
    (fail "missing declared worker-response child executable") pure
  bracket (createProcess (proc executable ["--worker", scratch])
      { std_in = CreatePipe, std_out = CreatePipe, std_err = Inherit })
    (\(_, _, _, child) -> terminateProcess child >> void (waitForProcess child)) $
    \(inputHandle, outputHandle, _, child) -> do
      input <- maybe (fail "missing worker stdin pipe") pure inputHandle
      output <- maybe (fail "missing worker stdout pipe") pure outputHandle
      BS.hPut input (BS.singleton 1)
      hFlush input
      ack <- exact output 1
      unless (ack == BS.singleton 1) (fail "missing transaction acknowledgement")
      forRequest input output "source-free" $ \code out err ->
        unless (code == 0
            && Just out == encodeEnsureExactInputsOutcomeWithin (toInteger limit) (ExactInputsNeedsAcquisition (replicate 64 'a') WorldNotResidentOnThisWorker)
            && err == "captured-control-debug")
          (fail "typed source-free result did not use the machine channel")
      forRequest input output "source-free-capture-overflow" $ \code out _ ->
        unless (code == 1 && BSC.isInfixOf "worker-failure" out
            && not (BSC.isInfixOf "TPEXO" out))
          (fail "capture overflow exposed an unconfirmed Ready result")
      forRequest input output "source-free-unbounded-reference" $ \code out err ->
        unless (code == 1 && BSC.isInfixOf "worker-failure" out
            && BS.length out < 1024 && BS.length out + BS.length err <= limit)
          (fail "typed response encoding forced or admitted an unbounded invalid reference")
      forRequest input output "source-free-rejected" $ \code out err ->
        unless (code == 0
            && Just out == encodeEnsureExactInputsOutcomeWithin (toInteger limit) (ExactInputsRejected AcquisitionRejected)
            && BS.null err)
          (fail "typed acquisition refusal was confused with transport failure")
      forRequest input output "stdout-overflow" $ \code out err -> do
        unless (code == 1 && BSC.isInfixOf "worker-failure" out && BS.length err < 1024)
          (fail "oversized stdout did not produce bounded infrastructure failure")
        unless (BS.length out < 1024) (fail "overflow diagnostic is not bounded")
      forRequest input output "exact-aggregate" $ \code out err ->
        unless (code == 0 && out == successReport
            && err == BS.replicate (limit `div` 2) 111
              <> BS.replicate (limit - limit `div` 2 - BS.length successReport) 101
            && BS.length out + BS.length err == limit)
          (fail "exact aggregate boundary was truncated or refused")
      forRequest input output "aggregate-overflow" $ \code out err ->
        unless (code == 1 && BSC.isInfixOf "worker-failure" out && BS.length out < 1024
            && BSC.isInfixOf "compiler stderr sample" err
            && BSC.isInfixOf "truncated=true" err && BS.length out + BS.length err <= limit)
          (fail "aggregate capture overflow was not refused")
      forRequest input output "next-request" $ \code out err ->
        unless (code == 0 && out == successReport && err == "complete-next-request")
          (fail "worker did not continue after oversized capture")
      let header = "TPNDX001" <> BS.replicate 32 1 <> BS.replicate 32 2
            <> BS.replicate 32 3 <> BS.replicate 32 4 <> put64 999999999999999999
          beginNative label = do
            BS.hPut input (BS.singleton 6 <> header <> frame "." <> frame label)
            hFlush input
          answer stage sequenceNumber wanted outcome reply = do
            observed <- exact output 161
            unless (observed == BS.singleton 4 <> header <> put64 stage <> put64 sequenceNumber)
              (fail "native event lost actual request/stage/sequence correlation")
            payload <- readFrame output
            unless (payload == wanted) (fail "native event payload changed through captured stdout")
            BS.hPut input (BS.singleton 5 <> header <> put64 stage <> put64 sequenceNumber
              <> BS.singleton outcome <> frame reply)
            hFlush input
          terminal expected = do
            tag <- exact output 1
            code <- word32 <$> exact output 4
            out <- readFrame output
            err <- readFrame output
            unless (tag == BS.singleton 0 && code == expected
                && if expected == 0 then out == successReport && BS.null err
                  else BSC.isInfixOf "actual native semantic refusal" out)
              (fail "native exchange exposed a premature or incorrect terminal result")
      beginNative "native-exchange"
      answer 3 1 "first-root" 0 "first-product"
      answer 4 2 "second-root" 0 "second-product"
      terminal 0
      beginNative "native-refusal"
      answer 0 1 "refused-root" 1 "actual-semantic-refusal"
      terminal 1
      forRequest input output "next-request" $ \code out err ->
        unless (code == 0 && out == successReport && err == "complete-next-request")
          (fail "semantic native refusal poisoned ordinary request completion")
      BS.hPut input (BS.singleton 0)
      hFlush input
      ackDone <- exact output 1
      unless (ackDone == BS.singleton 1) (fail "missing completed transaction acknowledgement")

      BS.hPut input (BS.singleton 1)
      hFlush input
      ackNext <- exact output 1
      unless (ackNext == BS.singleton 1) (fail "missing next transaction acknowledgement")
      BS.hPut input (BS.singleton 1 <> frame "." <> frame "throw")
      hFlush input
      ackAborted <- timeout 10000000 (exact output 1)
      unless (ackAborted == Just (BS.singleton 1))
        (fail "worker did not leave the failed transaction")

      BS.hPut input (BS.singleton 1)
      hFlush input
      ackRecovered <- exact output 1
      unless (ackRecovered == BS.singleton 1) (fail "worker did not accept a later transaction")
      forRequest input output "next-request" $ \code out err ->
        unless (code == 0 && out == successReport && err == "complete-next-request")
          (fail "capture was not restored after an async handler exception")
      BS.hPut input (BS.singleton 0)
      hFlush input
      ackFinal <- exact output 1
      unless (ackFinal == BS.singleton 1) (fail "missing recovered transaction acknowledgement")
      hClose input
      status <- waitForProcess child
      unless (status == ExitSuccess) (fail "worker failed to close cleanly")
      leftovers <- listDirectory scratch
      unless (null leftovers) (fail ("capture tempfiles retained: " ++ show leftovers))
      putStrLn "worker response bounds and cleanup: 1 passed"

checkCaptureSamples :: FilePath -> IO ()
checkCaptureSamples scratch = withSourceChild scratch $ \input output child -> do
  forM_ ["source-free-capture-overflow", "capture-primary-overflow"] $ \mode ->
    forRequest input output mode $ \code out err -> do
      assertReport "worker-failure" out
      assertFailedBudget limit code out err
      unless (captureHead `BS.isInfixOf` err && captureTail `BS.isInfixOf` err
          && BSC.isInfixOf (BSC.pack ("stderr_bytes=" ++ show (BS.length oversizedStderr))) err
          && BSC.isInfixOf "truncated=true" err && BS.length err < 70000)
        (fail "rejected capture lost measured size or distinctive head/tail evidence")
      assertSampleBudget limit err
      when (mode == "capture-primary-overflow") $
        unless (BSC.isInfixOf "distinctive-primary-capture-failure" out)
          (fail "capture overflow erased its primary source failure")
  forRequest input output "capture-overlap" $ \code out err -> do
    assertFailedBudget limit code out err
    unless (occurrences "single-overlap-marker" err == 1)
      (fail "short stderr sample split or duplicated its contiguous bytes")
    unless (BS.count 255 err == 1 && BS.count 254 err == 1)
      (fail "raw stderr sample expanded or discarded invalid UTF-8")
    unless (BSC.isInfixOf "omitted_stderr_bytes=0 capture_changed=false truncated=false" err)
      (fail "complete stderr sample invented truncation")
  forRequest input output "capture-changing" $ \code out err -> do
    unless (code == 1 && BSC.isInfixOf "capture changed while being read" out
        && not (BSC.isInfixOf "TPEXO" out) && BSC.isInfixOf "capture_changed=true truncated=true" err)
      (fail "capture growth sentinel exposed a successful typed response")
  forM_ [("native-budget",0),("native-capture-budget",0),("native-capture-budget",1)
      ,("native-capture-budget",16),("native-capture-budget",512)
      ,("native-capture-budget",4096),("native-capture-budget",131072)] $ \(mode,budget) -> do
    beginSource input mode
    (stage,number,payload) <- readDemand output
    unless (stage == 0 && number == 1 && payload == "small")
      (fail "capture budget did not use its actual native exchange")
    replyDemand input stage number 0 (BS.replicate (limit - 331 - BS.length payload - budget) 114)
    tag <- exact output 1
    code <- word32 <$> exact output 4
    out <- readFrame output
    err <- readFrame output
    unless (tag == BS.singleton 0) (fail "exhausted capture did not retain its failed terminal frame")
    assertFailedBudget budget code out err
    when (budget >= 512) (assertReport "worker-failure" out)
    when (budget >= 4096) $
      do
        unless (captureHead `BS.isInfixOf` err && captureTail `BS.isInfixOf` err
            && BSC.isInfixOf "truncated=true" err)
          (fail "remaining budget discarded bounded head/tail evidence")
        assertSampleBudget budget err
    forRequest input output "next-request" $ \nextCode nextOut nextErr ->
      unless (nextCode == 0 && nextOut == successReport && nextErr == "complete-next-request")
        (fail "capture-budget refusal poisoned the next request")
  finishSourceChild input output child
  leftovers <- listDirectory scratch
  unless (null leftovers) (fail "capture sampling retained temporary files")
  where
    occurrences marker bytes = case BS.breakSubstring marker bytes of
      (_,suffix) | BS.null suffix -> 0 :: Int
      (_,suffix) -> 1 + occurrences marker (BS.drop (BS.length marker) suffix)
    assertFailedBudget budget code out err = do
      let encoded = put32 code <> frame out <> frame err
      unless (code == 1 && BS.length out + BS.length err <= budget
          && BS.length encoded <= budget + 12 && not (BSC.isInfixOf "TPEXO" out))
        (fail ("failed capture exceeded its actual encoded budget or exposed Ready: " ++ show (budget,code,BS.length out,BS.length err)))
    assertSampleBudget budget err = do
      let field name = case BSC.breakSubstring (BSC.pack (name ++ "=")) err of
            (_,suffix) -> case reads (BSC.unpack (BSC.takeWhile (\c -> c >= '0' && c <= '9')
                (BS.drop (length name + 1) suffix))) of
              [(value,"")] -> pure (value :: Integer)
              _ -> fail ("stderr metadata lacks numeric field " ++ name)
      actualBudget <- field "budget_remaining_bytes"
      retained <- field "retained_stderr_bytes"
      headCount <- field "head_bytes"
      tailCount <- field "tail_bytes"
      unless (actualBudget == toInteger budget && retained == headCount + tailCount)
        (fail "stderr metadata lost original allowance or retained-byte count")

-- Real protocol channels must retire malformed accepted framing without
-- waiting for EOF or exposing an unconfirmed terminal result.
checkNativeExchangeFailures :: FilePath -> IO ()
checkNativeExchangeFailures scratch = do
  executable <- lookupEnv "TIDEPOOL_TEST_WORKER_RESPONSE_CHILD" >>= maybe
    (fail "missing declared worker-response child executable") pure
  forM_ ["owner","stage","sequence","outcome","oversize"] $ \mode ->
    bracket (createProcess (proc executable ["--worker",scratch])
        {std_in=CreatePipe,std_out=CreatePipe,std_err=Inherit})
      (\(_,_,_,child) -> terminateProcess child >> void (waitForProcess child)) $
      \(inputHandle,outputHandle,_,child) -> do
        input <- maybe (fail "missing native refusal stdin") pure inputHandle
        output <- maybe (fail "missing native refusal stdout") pure outputHandle
        BS.hPut input (BS.singleton 1)
        hFlush input
        ack <- exact output 1
        unless (ack == BS.singleton 1) (fail "native refusal lost BEGIN acknowledgement")
        let header = "TPNDX001" <> BS.replicate 32 1 <> BS.replicate 32 2
              <> BS.replicate 32 3 <> BS.replicate 32 4 <> put64 999999999999999999
            label = "native-exchange"
            stage = 3
        BS.hPut input (BS.singleton 6 <> header <> frame "." <> frame label)
        hFlush input
        observed <- exact output 161
        unless (observed == BS.singleton 4 <> header <> put64 stage <> put64 1)
          (fail "native refusal case did not reach its genuine outstanding demand")
        _ <- readFrame output
        let selectedHeader = if mode == "owner" then BS.take 40 header <> BS.singleton 9 <> BS.drop 41 header else header
            selectedStage = if mode == "stage" then stage + 1 else stage
            sequenceNumber = if mode == "sequence" then 2 else 1
            outcome = if mode == "outcome" then 2 else 0
            reply = "first-product"
            lengthAndBody = if mode == "oversize" then put32 (fromIntegral limit + 1) else frame reply
        BS.hPut input (BS.singleton 5 <> selectedHeader <> put64 selectedStage <> put64 sequenceNumber
          <> BS.singleton outcome <> lengthAndBody)
        hFlush input
        terminal <- timeout 10000000 (waitForProcess child)
        unless (case terminal of Just (ExitFailure _) -> True; _ -> False)
          (fail ("malformed or exhausted native exchange did not retire: " ++ mode))
        emitted <- BS.hGet output 1
        unless (BS.null emitted) (fail "malformed native exchange emitted an unconfirmed terminal result")
        hClose input
        hClose output
  leftovers <- listDirectory scratch
  unless (null leftovers) (fail "malformed native exchange retained capture files")

-- The subprocess owns real request channels. No test constructor can issue an
-- exchange or borrow independently of the active handler.
checkSourceBorrowing :: FilePath -> IO ()
checkSourceBorrowing scratch = withSourceChild scratch $ \input output child -> do
  beginSource input "source-concurrent"
  payloads <- replicateM 3 $ do
    (stage,number,payload) <- readDemand output
    unless (stage == 3) (fail "concurrent SOURCE stage changed")
    replyDemand input stage number 0 "observed"
    pure (number,payload)
  unless (sort (map fst payloads) == [1,2,3]
      && sort (map snd payloads) == sort (map sourcePayload ["left","right","left"]))
    (fail "concurrent SOURCE frames were interleaved, lost, or duplicated")
  (stage,number,actualSource) <- readDemand output
  unless (stage == 3 && number == 4 && actualSource == dependencyPacket "TPDEPENDENCYQUERY1" 0)
    (fail "actual DependencyPlan SOURCE encoder was not accepted")
  replyDemand input stage number 0 (dependencyPacket "TPDEPENDENCYREPLY1" 0)
  sourceTerminal output
  beginSource input "source-stale"
  (currentStage,currentNumber,current) <- readDemand output
  unless (currentStage == 5 && currentNumber == 1 && current == sourcePayload "current")
    (fail "stale request/stage borrow wrote a frame")
  replyDemand input currentStage currentNumber 0 "observed"
  sourceTerminal output
  beginSource input "source-kind"
  (nativeStage,nativeNumber,actualNative) <- readDemand output
  unless (nativeStage == 0 && nativeNumber == 1 && actualNative == dependencyPacket "TPDEPENDENCYQUERY1" 1)
    (fail "actual DependencyPlan native encoder changed")
  replyDemand input nativeStage nativeNumber 0 (dependencyPacket "TPDEPENDENCYREPLY1" 1)
  (echoStage,echoNumber,echo) <- readDemand output
  unless (echoStage == 0 && echoNumber == 2 && echo == "request-native-encoding")
    (fail "native query echo control changed")
  replyDemand input echoStage echoNumber 0 actualNative
  sourceTerminal output
  beginSource input "source-semantic"
  forM_ [(1,"malformed-semantic-reply"),(2,dependencyPacket "TPDEPENDENCYREPLY1" 0)] $ \(expectedNumber,body) -> do
    (semanticStage,semanticNumber,query) <- readDemand output
    unless (semanticStage == 0 && semanticNumber == expectedNumber && query == dependencyPacket "TPDEPENDENCYQUERY1" 0)
      (fail "fully framed semantic refusal corrupted the transport")
    replyDemand input semanticStage semanticNumber 0 body
  sourceTerminal output
  BS.hPut input (BS.singleton 0)
  hFlush input
  ended <- exact output 1
  unless (ended == BS.singleton 1) (fail "SOURCE borrowing lost END")
  hClose input
  status <- waitForProcess child
  unless (status == ExitSuccess) (fail "SOURCE borrowing child did not exit cleanly")

-- Both valid and stale borrowers queue behind the actual outstanding exchange.
-- The next bytes must be the failed terminal: another demand is a failure.
checkSourceRefusal :: FilePath -> IO ()
checkSourceRefusal scratch = withSourceChild scratch $ \input output child -> do
  beginSource input "source-refusal"
  (stage,number,payload) <- readDemand output
  unless (stage == 3 && number == 1 && payload == dependencyPacket "TPDEPENDENCYQUERY1" 0)
    (fail "first refusal did not reach actual SOURCE demand")
  writeFile (scratch ++ "/refusal-frame") "observed"
  awaitFile (scratch ++ "/refusal-waiters")
  replyDemand input stage number 1 firstRefusal
  sourceFailedTerminal output "worker-failure" "NativeDemandRejected OriginalUnavailable"
  beginSource input "source-stale"
  (freshStage,freshNumber,freshPayload) <- readDemand output
  unless (freshStage == 5 && freshNumber == 1 && freshPayload == sourcePayload "current")
    (fail "refusal replay leaked state into the next request")
  replyDemand input freshStage freshNumber 0 "observed"
  sourceTerminal output
  beginSource input "refusal-malformed"
  (badStage,badNumber,_) <- readDemand output
  replyDemand input badStage badNumber 1 "malformed-semantic-refusal"
  sourceFailedTerminal output "worker-failure" "malformed refusal retained"
  finishSourceChild input output child
  removeFile (scratch ++ "/refusal-frame")
  removeFile (scratch ++ "/refusal-waiters")

checkRefusalTerminal :: FilePath -> IO ()
checkRefusalTerminal scratch = do
  -- Returned diagnostics carry presentation, while the typed completion owns
  -- success or failure. Neither returned severity may override a refusal.
  withSourceChild scratch $ \input output child -> do
    forRequest input output "diagnostic-error" $ \code out _ -> do
      assertReportMessages "success" [("error","typed-diagnostic-error")] out
      unless (code == 0) (fail "returned diagnostic severity changed completion authority")
    forRequest input output "diagnostic-warning" $ \code out _ -> do
      assertReportMessages "success" [("warning","typed-diagnostic-warning")] out
      unless (code == 0) (fail "DiagnosticResponse warnings did not preserve success")
    forM_ ["refusal-error","refusal-render-failure"] $ \mode -> do
      beginSource input mode
      (stage,number,_) <- readDemand output
      replyDemand input stage number 1 firstRefusal
      let (outcome,message) = if mode == "refusal-error"
            then ("source-failure","typed-source-rejection") else ("worker-failure","capture exceeds")
      sourceFailedTerminal output outcome message
    finishSourceChild input output child
  forM_ ["refusal-swallowed","refusal-returned-error","refusal-warning"] $ \mode ->
    withSourceChild scratch $ \input output child -> do
      beginSource input mode
      (stage,number,_) <- readDemand output
      replyDemand input stage number 1 firstRefusal
      finished <- timeout 10000000 (waitForProcess child)
      unless (case finished of Just (ExitFailure _) -> True; _ -> False)
        (fail "swallowed semantic refusal did not retire instead of succeeding")
      bytes <- BS.hGet output 1
      unless (BS.null bytes) (fail "swallowed semantic refusal emitted a terminal or retry")

sourceFailedTerminal :: Handle -> String -> String -> IO ()
sourceFailedTerminal output outcome message = do
  tag <- exact output 1
  code <- word32 <$> exact output 4
  out <- readFrame output
  _ <- readFrame output
  unless (tag == BS.singleton 0 && code == 1)
    (fail ("refused request lost its single failed terminal: " ++ show (tag,code,out)))
  assertReportMessages outcome [("error",message)] out

finishSourceChild :: Handle -> Handle -> ProcessHandle -> IO ()
finishSourceChild input output child = do
  BS.hPut input (BS.singleton 0)
  hFlush input
  ended <- exact output 1
  unless (ended == BS.singleton 1) (fail "semantic refusal lost clean END")
  hClose input
  status <- waitForProcess child
  unless (status == ExitSuccess) (fail "semantic refusal poisoned worker transaction")

checkSourceBorrowCancellation :: FilePath -> IO ()
checkSourceBorrowCancellation scratch = forM_ ["source-cancel","source-partial"] $ \mode ->
  withSourceChild scratch $ \input output child -> do
    beginSource input mode
    (_,_,payload) <- readDemand output
    unless (payload == sourcePayload (if mode == "source-cancel" then "blocked-read" else "partial"))
      (fail "SOURCE cancellation/partial case lost its initial full frame")
    if mode == "source-cancel"
      then writeFile (scratch ++ "/cancel-source") "cancel"
      else BS.hPut input (BS.singleton 5 <> BS.take 10 sourceHeader) >> hFlush input >> hClose input
    -- A blocked read and a blocked gate waiter must both settle; poison must
    -- prevent any retry or terminal frame after either partial wire history.
    finished <- timeout 10000000 (waitForProcess child)
    unless (case finished of Just (ExitFailure _) -> True; _ -> False)
      (fail ("SOURCE cancellation/partial frame did not retire within safeguard: " ++ BSC.unpack mode))
    emitted <- BS.hGet output 1
    unless (BS.null emitted) (fail "poisoned SOURCE borrow wrote retry or terminal bytes")

sourceHeader :: BS.ByteString
sourceHeader = "TPNDX001" <> BS.replicate 32 1 <> BS.replicate 32 2
  <> BS.replicate 32 3 <> BS.replicate 32 4 <> put64 999999999999999999

dependencyPacket :: BS.ByteString -> Word64 -> BS.ByteString
dependencyPacket tag origin = BS.singleton 0x83 <> cborText tag <> BS.pack [fromIntegral origin,0x80]

beginSource :: Handle -> BS.ByteString -> IO ()
beginSource input label = do
  BS.hPut input (BS.singleton 6 <> sourceHeader <> frame "." <> frame label)
  hFlush input

readDemand :: Handle -> IO (Word64,Word64,BS.ByteString)
readDemand output = do
  header <- exact output 161
  unless (BS.take 145 header == BS.singleton 4 <> sourceHeader)
    (fail "SOURCE demand lost its exact request binding")
  payload <- readFrame output
  pure (number (BS.take 8 (BS.drop 145 header)),number (BS.drop 153 header),payload)
  where number = BS.foldr (\byte total -> fromIntegral byte .|. (total `shiftL` 8)) 0

replyDemand :: Handle -> Word64 -> Word64 -> Word8 -> BS.ByteString -> IO ()
replyDemand input stage number outcome body = do
  BS.hPut input (BS.singleton 5 <> sourceHeader <> put64 stage <> put64 number <> BS.singleton outcome <> frame body)
  hFlush input

sourceTerminal :: Handle -> IO ()
sourceTerminal output = do
  tag <- exact output 1
  code <- word32 <$> exact output 4
  out <- readFrame output
  err <- readFrame output
  unless (tag == BS.singleton 0 && code == 0 && out == successReport && BS.null err)
    (fail ("SOURCE exchange did not finish successfully: " ++ show (tag,code,out,err)))

withSourceChild :: FilePath -> (Handle -> Handle -> ProcessHandle -> IO a) -> IO a
withSourceChild scratch use = do
  executable <- lookupEnv "TIDEPOOL_TEST_WORKER_RESPONSE_CHILD" >>= maybe
    (fail "missing declared worker-response child executable") pure
  bracket (createProcess (proc executable ["--worker",scratch])
      {std_in=CreatePipe,std_out=CreatePipe,std_err=Inherit})
    (\(_,_,_,child) -> terminateProcess child >> void (waitForProcess child)) $
    \(inputHandle,outputHandle,_,child) -> do
      input <- maybe (fail "missing SOURCE stdin") pure inputHandle
      output <- maybe (fail "missing SOURCE stdout") pure outputHandle
      BS.hPut input (BS.singleton 1)
      hFlush input
      ack <- exact output 1
      unless (ack == BS.singleton 1) (fail "SOURCE child lost BEGIN")
      completed <- timeout 10000000 (use input output child)
      maybe (fail "SOURCE protocol control timed out") pure completed

checkPartialAcquisition :: FilePath -> IO ()
checkPartialAcquisition scratch = do
  executable <- lookupEnv "TIDEPOOL_TEST_WORKER_RESPONSE_CHILD" >>= maybe
    (fail "missing declared worker-response child executable") pure
  bracket (createProcess (proc executable ["--worker-one-fd-slot", scratch])
      { std_in = CreatePipe, std_out = CreatePipe, std_err = Inherit })
    (\(_, _, _, child) -> terminateProcess child >> void (waitForProcess child)) $
    \(inputHandle, outputHandle, _, child) -> do
      input <- maybe (fail "missing limited worker stdin pipe") pure inputHandle
      output <- maybe (fail "missing limited worker stdout pipe") pure outputHandle
      BS.hPut input (BS.singleton 1)
      hFlush input
      ack <- exact output 1
      unless (ack == BS.singleton 1) (fail "missing limited transaction acknowledgement")
      forRequest input output "partial-open" $ \code out _ ->
        unless (code == 1 && BSC.isInfixOf "worker-failure" out)
          (fail "partial capture acquisition did not deliver its single failure report")
      ackPartial <- timeout 10000000 (exact output 1)
      unless (ackPartial == Just (BS.singleton 1))
        (fail "second tempfile acquisition did not unwind the transaction")
      BS.hPut input (BS.singleton 1)
      hFlush input
      ackNext <- exact output 1
      unless (ackNext == BS.singleton 1) (fail "worker did not accept a later transaction")
      forRequest input output "next-request" $ \code out err ->
        unless (code == 0 && out == successReport && err == "complete-next-request")
          (fail "partial capture acquisition leaked resources")
      BS.hPut input (BS.singleton 0)
      hFlush input
      ackRecovered <- exact output 1
      unless (ackRecovered == BS.singleton 1) (fail "missing post-recovery acknowledgement")
      hClose input
      status <- waitForProcess child
      unless (status == ExitSuccess) (fail "worker failed after partial acquisition recovery")
      leftovers <- listDirectory scratch
      unless (null leftovers) (fail ("partial acquisition retained tempfiles: " ++ show leftovers))

checkSourceFreeCleanup :: FilePath -> IO ()
checkSourceFreeCleanup root = mapM_ one
  ["source-free-capture-failure", "source-free-rejected-capture-failure"]
  where
    one mode = do
      let scratch = root ++ "/" ++ mode
      createDirectory scratch
      checkSourceFreeCleanupAt mode scratch

checkSourceFreeCleanupAt :: String -> FilePath -> IO ()
checkSourceFreeCleanupAt mode scratch = do
  executable <- lookupEnv "TIDEPOOL_TEST_WORKER_RESPONSE_CHILD" >>= maybe
    (fail "missing declared worker-response child executable") pure
  bracket (createProcess (proc executable ["--worker", scratch])
      { std_in = CreatePipe, std_out = CreatePipe, std_err = Inherit })
    (\(_, _, _, child) -> terminateProcess child >> void (waitForProcess child)) $
    \(inputHandle, outputHandle, _, child) -> do
      input <- maybe (fail "missing source-free worker stdin pipe") pure inputHandle
      output <- maybe (fail "missing source-free worker stdout pipe") pure outputHandle
      BS.hPut input (BS.singleton 1)
      hFlush input
      ack <- exact output 1
      unless (ack == BS.singleton 1) (fail "missing source-free transaction acknowledgement")
      forRequest input output mode $ \code out _ -> do
        unless (code == 1 && BSC.isInfixOf "worker-failure" out
            && not (BSC.isInfixOf "TPEXO" out))
          (fail "capture cleanup failure exposed an unconfirmed Ready result")
        if mode == "source-free-rejected-capture-failure"
          then unless (BSC.isInfixOf "AcquisitionRejected" out)
            (fail "unsafe capture discarded the typed acquisition refusal")
          else pure ()
      -- Keep stdin live: EOF would independently terminate a worker that had
      -- incorrectly continued after its unsafe response cleanup.
      terminal <- timeout 10000000 (waitForProcess child)
      case terminal of
        Just (ExitFailure _) -> pure ()
        _ -> fail "unsafe source-free cleanup did not retire the worker"
      hClose input
      leftovers <- listDirectory scratch
      unless (null leftovers) (fail ("source-free capture retained tempfiles: " ++ show leftovers))

catchThreadKilled :: AsyncException -> IO ()
catchThreadKilled ThreadKilled = pure ()
catchThreadKilled failure = throwIO failure

catchResourceExhaustion :: IOException -> IO ()
catchResourceExhaustion failure
  | isFullError failure = pure ()
  | otherwise = throwIO failure

-- The worker child leaves exactly one descriptor slot available, so capture
-- opens its stdout file and fails while acquiring the stderr file.
withOneFreeFd :: IO a -> IO a
withOneFreeFd action = do
  ResourceLimits oldSoft hard <- getResourceLimit ResourceOpenFiles
  testSoft <- case hard of
    ResourceLimit hardMaximum -> pure (ResourceLimit (min 64 hardMaximum))
    ResourceLimitInfinity -> pure (ResourceLimit 64)
    ResourceLimitUnknown -> fail "cannot determine open-file hard limit for worker test"
  setResourceLimit ResourceOpenFiles (ResourceLimits testSoft hard)
  held <- fillUntilExhausted []
  action `finally` do
    mapM_ hClose held
    setResourceLimit ResourceOpenFiles (ResourceLimits oldSoft hard)
  where
    fillUntilExhausted held = do
      result <- tryDuplicate
      case result of
        Right handle -> fillUntilExhausted (handle : held)
        Left failure
          | isFullError failure -> case held of
              one : rest -> hClose one >> pure rest
              [] -> throwIO failure
          | otherwise -> throwIO failure
    tryDuplicate = do
      result <- try (hDuplicate stdin)
      case result of
        Left failure -> pure (Left (failure :: IOException))
        Right handle -> pure (Right handle)

forRequest :: Handle -> Handle -> String -> (Word32 -> BS.ByteString -> BS.ByteString -> IO ()) -> IO ()
forRequest input output label assertion = do
  BS.hPut input (BS.singleton 1 <> frame "." <> frame (BSC.pack label))
  hFlush input
  received <- timeout 10000000 (readResponse output assertion)
  maybe (fail "worker response timed out") pure received

readResponse :: Handle -> (Word32 -> BS.ByteString -> BS.ByteString -> IO ()) -> IO ()
readResponse output assertion = do
  code <- word32 <$> exact output 4
  out <- readFrame output
  err <- readFrame output
  assertion code out err

exact :: Handle -> Int -> IO BS.ByteString
exact handle count = do
  bytes <- BS.hGet handle count
  unless (BS.length bytes == count) (fail "truncated test response")
  pure bytes

readFrame :: Handle -> IO BS.ByteString
readFrame handle = do
  count <- word32 <$> exact handle 4
  unless (fromIntegral count <= limit) (fail "unbounded test response")
  exact handle (fromIntegral count)

frame :: BS.ByteString -> BS.ByteString
frame bytes = put32 (fromIntegral (BS.length bytes)) <> bytes

put32 :: Word32 -> BS.ByteString
put32 value = BS.pack [fromIntegral (value `shiftR` n) | n <- [0, 8, 16, 24]]

put64 :: Word64 -> BS.ByteString
put64 value = BS.pack [fromIntegral (value `shiftR` n) | n <- [0,8..56]]

word32 :: BS.ByteString -> Word32
word32 bytes = foldr (.|.) 0 [fromIntegral (BS.index bytes i) `shiftL` (8 * i) | i <- [0..3]]

-- Real resident and bound compiler owners feed the same production transport.
-- Only the capture files in this child's private TMPDIR are faulted; no compiler
-- result, executor, or cleanup assessment is manufactured by the test.
compilerClusterChild :: FilePath -> IO ()
compilerClusterChild scratch = do
  let captures = scratch ++ "/captures"
      source = scratch ++ "/CompletionControl.hs"
  createDirectory captures
  setEnv "TMPDIR" captures
  originalCapabilities <- getNumCapabilities
  withResidentCompilerScopes [scratch] $ \runScope ->
    runWorkerLoop $ \transaction -> runScope (pure ()) $ \scope ->
      transaction $ \sink _ _ payload -> do
        let mode = BSC.unpack payload
        let primaryFailure = mode `elem` ["source-refusal", "read-primary", "remove-primary"]
        writeFile source (if primaryFailure
          then "module CompletionControl where\nresult :: Int\nresult = True\n"
          else "module CompletionControl where\nresult :: Int\nresult = 41\n")
        request <- case workerRequestFromArgv (workerArgv [Input source, Include scratch, CheckSource]) of
          Right (Just value) -> pure value
          _ -> fail "invalid real compiler control request"
        completed <- flattenCompletion <$> captureCompletion
          (withBoundCompilerRequest sink scope (admitFixtureRequest request) $ \bound -> do
            body <- captureCompletion $ do
              _ <- compileCheckedRequest bound CheckedCompilationEnvironment mempty GeneralCompile Nothing source
              if mode == "cancel" then throwIO ThreadKilled
                else pure [Diag Nothing DiagWarning "original-cluster-warning"]
            case mode of
              "read-success" -> removeCaptureFiles captures
              "read-primary" -> removeCaptureFiles captures
              "remove-success" -> setFileMode captures 0o500
              "remove-primary" -> setFileMode captures 0o500
              _ -> pure ()
            finishCompletion body)
        restoredCapabilities <- getNumCapabilities
        unless (restoredCapabilities == originalCapabilities)
          (fail "bound compiler did not restore its admitted capabilities")
        pure (fmap DiagnosticResponse completed)

removeCaptureFiles :: FilePath -> IO ()
removeCaptureFiles captures = do
  names <- listDirectory captures
  let owned = filter (\name -> "tidepool-worker-stdout" `isPrefixOf` name
                    || "tidepool-worker-stderr" `isPrefixOf` name) names
  unless (length owned == 2) (fail ("expected exactly two active capture files: " ++ show names))
  mapM_ (removeFile . ((captures ++ "/") ++)) owned

checkCompilerClusterReuse :: FilePath -> IO ()
checkCompilerClusterReuse scratch = withCompilerCluster scratch $ \input output child -> do
  forRequest input output "source-refusal" $ \code out _ -> do
    assertReport "source-failure" out
    unless (code == 1 && BSC.isInfixOf "source-failure" out && BSC.count '\n' out == 1)
      (fail "real source refusal did not produce exactly one source report")
  forRequest input output "healthy" $ \code out _ -> do
    assertReport "success" out
    unless (code == 0 && BSC.isInfixOf "original-cluster-warning" out
        && BSC.isInfixOf "success" out && BSC.count '\n' out == 1)
      (fail "clean source refusal prevented the next real request")
  BS.hPut input (BS.singleton 0)
  hFlush input
  ack <- exact output 1
  unless (ack == BS.singleton 1) (fail "clean cluster did not confirm transaction END")
  hClose input
  status <- waitForProcess child
  unless (status == ExitSuccess) (fail "clean compiler cluster did not retire")
  assertNoCaptureFiles scratch

checkCompilerClusterCleanup :: FilePath -> IO ()
checkCompilerClusterCleanup scratch = mapM_ one
  ["read-success", "read-primary", "remove-success", "remove-primary"]
  where
    one mode = do
      let directory = scratch ++ "/" ++ mode
      createDirectory directory
      (withCompilerCluster directory $ \input output child -> do
        forRequest input output mode $ \code out _ -> do
          assertReport "worker-failure" out
          unless (code == 1 && BSC.isInfixOf "worker-failure" out
              && BSC.count '\n' out == 1)
            (fail "unsafe real capture did not deliver one worker-failure report")
          let originals = if mode `elem` ["read-primary", "remove-primary"]
                then ["CompletionControl.hs", "Int", "Bool"] else ["original-cluster-warning"]
          unless (all (`BSC.isInfixOf` out) originals)
            (fail "capture failure erased the original body outcome")
          unless (BSC.isInfixOf (if take 4 mode == "read" then "CaptureRead" else "CaptureRemove") out)
            (fail "capture failure lost its exact cleanup stage")
        ended <- timeout 10000000 (BS.hGet output 1)
        unless (ended == Just BS.empty)
          (fail "unsafe capture acknowledged END or accepted another request")
        status <- timeout 10000000 (waitForProcess child)
        unless (case status of Just (ExitFailure _) -> True; _ -> False)
          (fail "unsafe capture did not physically retire its worker"))
        `finally` setFileMode (directory ++ "/captures") 0o700

checkCompilerClusterCancellation :: FilePath -> IO ()
checkCompilerClusterCancellation scratch = withCompilerCluster scratch $ \input output child -> do
  BS.hPut input (BS.singleton 1 <> frame "." <> frame "cancel")
  hFlush input
  ended <- timeout 10000000 (BS.hGet output 1)
  unless (ended == Just BS.empty) (fail "cancellation became a report or END acknowledgement")
  status <- timeout 10000000 (waitForProcess child)
  unless (case status of Just (ExitFailure _) -> True; _ -> False)
    (fail "cancelled compiler cluster did not retire")
  assertNoCaptureFiles scratch

withCompilerCluster :: FilePath -> (Handle -> Handle -> ProcessHandle -> IO a) -> IO a
withCompilerCluster scratch use = do
  started <- getMonotonicTimeNSec
  executable <- lookupEnv "TIDEPOOL_TEST_WORKER_RESPONSE_CHILD" >>= maybe
    (fail "missing declared compiler-cluster child") pure
  bracket (createProcess (proc executable ["--compiler-cluster", scratch])
      { std_in = CreatePipe, std_out = CreatePipe, std_err = Inherit })
    (\(_, _, _, child) -> terminateProcess child >> void (waitForProcess child)) $
    \(inputHandle, outputHandle, _, child) -> do
      input <- maybe (fail "missing compiler-cluster stdin") pure inputHandle
      output <- maybe (fail "missing compiler-cluster stdout") pure outputHandle
      BS.hPut input (BS.singleton 1)
      hFlush input
      -- A bounded control safeguard, not a production startup deadline or
      -- evidence that cold GHC setup fits it. Retain actual startup separately.
      ack <- timeout 10000000 (exact output 1)
      finished <- getMonotonicTimeNSec
      BSC.hPutStrLn stderr (BSC.pack ("compiler-cluster BEGIN elapsed-ns=" ++ show (finished - started)))
      unless (ack == Just (BS.singleton 1)) (fail "real compiler cluster did not admit BEGIN within control budget")
      use input output child

assertNoCaptureFiles :: FilePath -> IO ()
assertNoCaptureFiles scratch = do
  names <- listDirectory (scratch ++ "/captures")
  unless (all (not . isPrefixOf "tidepool-worker-") names)
    (fail "real compiler cluster retained a capture file")

-- Independent JSON parsing checks the report outcome and diagnostic fields,
-- and refuses concatenated terminal reports or malformed data.
assertReport :: String -> BS.ByteString -> IO ()
assertReport expected = assertReportMessages expected []

assertReportMessages :: String -> [(String,String)] -> BS.ByteString -> IO ()
assertReportMessages expected messages bytes = do
  python <- lookupEnv "TIDEPOOL_TEST_PYTHON" >>= maybe
    (fail "missing declared JSON verifier") pure
  (status, _, diagnostic) <- readProcessWithExitCode python
    (["-c", "import json,sys; r=json.loads(bytes(json.loads(sys.stdin.read())).decode('utf-8')); assert r['version']==2; assert r['outcome']==sys.argv[1]; assert isinstance(r['diagnostics'],list); assert all(any(d['severity']==severity and message in d['message'] for d in r['diagnostics']) for severity,message in zip(sys.argv[2::2],sys.argv[3::2]))", expected]
      ++ concatMap (\(severity,message) -> [severity,message]) messages)
    (show (BS.unpack bytes))
  unless (status == ExitSuccess) (fail ("terminal report is not one complete document: " ++ diagnostic))

-- Fixture requests pass the production pure admission before compiler binding.
admitFixtureRequest :: WorkerRequest -> AdmittedWorkerRequest
admitFixtureRequest request = either (error . show) id (admitWorkerRequest request)

-- Use the worker's production inherited-FD contract. These constants are
-- AF_UNIX and SOCK_STREAM on the pinned Linux target.
foreign import ccall unsafe "socketpair" socketPair :: CInt -> CInt -> CInt -> Ptr CInt -> IO CInt

withLaneSocket :: (Handle -> CInt -> IO a) -> IO a
withLaneSocket use = allocaArray 2 $ \fds -> do
  throwErrnoIfMinus1_ "worker socketpair" (socketPair 1 1 0 fds)
  parent <- Fd <$> peekElemOff fds 0
  child <- peekElemOff fds 1
  bracket (pure child) (closeFd . Fd) $ \descriptor -> do
    setFdOption parent CloseOnExec True
    bracket (fdToHandle parent) hClose $ \stream ->
      use stream descriptor

data SharedCase = RearmBegin | RearmLane | RearmSource | FailRelease deriving Eq

sharedChild :: SharedCase -> IO ()
sharedChild expected = do
  entered <- newEmptyMVar
  released <- newEmptyMVar
  result <- try $ runConcurrentWorkerLoop $ \transaction -> transaction $ \sink native _ payload ->
    captureCompletion $ do
      compilerDiagnostic (BSC.unpack payload)
      case payload of
        "waiting" -> do
          exchange <- maybe (fail "missing shared demand exchange") pure native
          let blocked = if expected == RearmSource then do
                borrowed <- borrowSourceDemand exchange 3
                (_,done) <- startChild (exchangeSourceDemand borrowed (sourcePayload "demand"))
                -- GHC Make drains delegated work before releasing its session,
                -- even if the handler is interrupted while the callback waits.
                void (readMVar done) `finally` void (readMVar done)
              else void (exchangeNativeDemand exchange 3 "demand")
          (putMVar entered () >> blocked) `finally` putMVar released ()
        "sibling" -> unless (expected == RearmBegin) (takeMVar entered)
        "release-failure" -> do
          takeMVar entered
          withCompletionRelease ExecutorStop (pure ()) (\() -> fail "unsafe lane release")
            (const (captureCompletion (pure ()))) >>= finishCompletion
        "rearmed" -> pure ()
        "after" -> unless (expected == RearmBegin) (takeMVar released)
        _ -> fail "unexpected shared lane request"
      withCompilerExecutor sink serialCompilerExecutionGrant (\executor ->
        captureCompletion $ void $ runCompilerTasks executor compilerDiagnostic
          (\_ _ -> pure ()) ["executor " ++ BSC.unpack payload]) >>= finishCompletion
      pure (DiagnosticResponse [])
  case (expected,result) of
    (FailRelease,Right ()) -> fail "unsafe cleanup acknowledged"
    (FailRelease,Left (_ :: RequestReleaseFailure)) -> do
      joined <- tryTakeMVar released
      unless (joined == Just ()) (fail "compiler shutdown preceded sibling release")
    (_,Right ()) -> pure ()
    (_,Left failure) -> throwIO failure

foreign import ccall unsafe "socket" unixSocket :: CInt -> CInt -> CInt -> IO CInt
foreign import ccall unsafe "bind" bindSocket :: CInt -> Ptr CUShort -> CUInt -> IO CInt
foreign import ccall unsafe "getsockname" socketName :: CInt -> Ptr CUShort -> Ptr CUInt -> IO CInt
foreign import ccall unsafe "listen" listenSocket :: CInt -> CInt -> IO CInt
foreign import ccall unsafe "connect" connectSocket :: CInt -> Ptr CUShort -> CUInt -> IO CInt

-- Linux autobinds an abstract address when bind receives only sun_family.
-- Queue the replacement before cancellation, as the daemon does.
withReplacement :: (CInt -> Handle -> IO a) -> IO a
withReplacement use = bracket open (closeFd . Fd) $ \listener ->
  allocaBytes 110 $ \address -> with 110 $ \size -> do
    poke address 1
    throwErrnoIfMinus1_ "worker bind" (bindSocket listener address 2)
    throwErrnoIfMinus1_ "worker getsockname" (socketName listener address size)
    actual <- peek size
    throwErrnoIfMinus1_ "worker listen" (listenSocket listener 1)
    fresh <- open
    setFdOption (Fd fresh) CloseOnExec True
    bracket (fdToHandle (Fd fresh)) hClose $ \stream -> do
      throwErrnoIfMinus1_ "worker connect" (connectSocket fresh address actual)
      use listener stream
  where open = throwErrnoIfMinus1 "worker socket" (unixSocket 1 1 0)

withSharedWorker :: String -> CInt -> [CInt] -> (Handle -> Handle -> Handle -> ProcessHandle -> IO ()) -> IO ()
withSharedWorker role listener descriptors use = do
  executable <- lookupEnv "TIDEPOOL_TEST_WORKER_RESPONSE_CHILD" >>= maybe
    (fail "missing declared worker-response child executable") pure
  inherited <- getEnvironment
  let key = "TIDEPOOL_WORKER_FDS"
      rearm = "TIDEPOOL_WORKER_REARM_FD"
      options = (proc executable [role])
        { env = Just ((key,intercalate "," (map show descriptors)) : (rearm,show listener)
            : ("TIDEPOOL_LOG","debug") : filter (\(k,_) -> k /= key && k /= rearm && k /= "TIDEPOOL_LOG") inherited)
        , std_in=CreatePipe, std_out=CreatePipe, std_err=CreatePipe, close_fds=False }
  withCreateProcess options $ \input output errors child -> do
    control <- maybe (fail "missing shared stdin") pure input
    confirmation <- maybe (fail "missing shared stdout") pure output
    diagnostics <- maybe (fail "missing shared stderr") pure errors
    use control confirmation diagnostics child

partialBootChild :: IO ()
partialBootChild = do
  failure <- try (runConcurrentWorkerLoop (\_ -> fail "unexpected transaction during boot"))
  case failure of
    Left e | ioeGetErrorType e == ioeGetErrorType (errnoToIOError "lane" eBADF Nothing Nothing) -> pure ()
    Left e -> throwIO e
    Right () -> fail "invalid descriptor was accepted"

checkPartialLaneBoot :: IO ()
checkPartialLaneBoot = withReplacement $ \listener _ ->
  withLaneSocket $ \_ first ->
    -- The second descriptor passes structural decoding but cannot be opened.
    withSharedWorker "--shared-partial" listener [first, maxBound] $ \_ control _ child -> do
      result <- timeout 10000000 ((,) <$> BS.hGet control 1 <*> waitForProcess child)
      unless (result == Just (BS.empty, ExitSuccess))
        (fail ("partial lane setup acknowledged or failed cleanup " ++ show result))

checkSharedChannels :: SharedCase -> IO ()
checkSharedChannels scenario = withReplacement $ \listener rearmed ->
  withLaneSocket $ \sibling first -> withLaneSocket $ \waiting second -> do
    let role = case scenario of
          RearmBegin -> "--shared-begin"
          RearmLane -> "--shared"
          RearmSource -> "--shared-source"
          FailRelease -> "--shared-unsafe"
        exchange channel frameBytes = do
          BS.hPut channel frameBytes
          hFlush channel
          exact channel 1 >>= \ack -> unless (ack == BS.singleton 1) (fail "missing shared ACK")
        response channel label = forRequest channel channel label $ \code out err ->
          unless (code == 0 && out == successReport &&
              err == BSC.pack (label ++ "\nexecutor " ++ label ++ "\n")) $
            fail ("unexpected shared response " ++ show (code,out,err))
        begin channel admission = exchange channel (BS.singleton 2 <> put64 admission)
        siblingId = 0x8000000102030405
        freshId = maxBound :: Word64
    withSharedWorker role listener [first, second] $ \control confirmation diagnostics child -> do
      let next = do
            row <- BSC.unpack <$> BSC.hGetLine diagnostics
            if isInfixOf "\"target\":\"worker_response\"" row then pure row else next
          checkOwner :: Int -> Word64 -> Int -> IO ()
          checkOwner lane admission ordinal =
            forM_ ["encode_started","encoded","put_returned","flush_returned"] $ \event -> do
              row <- next
              let expected = [ "\"admission_id\":" ++ show admission ++ ","
                             , "\"request_ordinal\":" ++ show ordinal ++ ","
                             , "\"worker_lane\":" ++ show lane
                             , "\"event\":\"" ++ event ++ "\"" ]
              unless (all (flip isInfixOf row) expected && not (isInfixOf "transaction_ordinal" row)) $
                fail ("wrong shared response identity " ++ row)
      -- The child uses the single-capability RTS with two inherited sockets.
      boot <- timeout 10000000 (exact confirmation 16)
      unless (boot == Just ("TPLANE05" <> put32 2 <> put32 1))
        (fail ("unexpected shared boot " ++ show boot))
      result <- timeout 10000000 $ do
        if scenario == RearmBegin then do
          -- The first admission cannot complete. Cancel this socket before
          -- the worker has enough of its BEGIN to enter a transaction.
          BS.hPut waiting (BS.singleton 2 <> BS.take 3 (put64 41))
          hFlush waiting
        else do
          begin waiting 41
          let header = "TPNDX001" <> BS.replicate 136 9
          BS.hPut waiting (BS.singleton 6 <> header <> frame "." <> frame "waiting")
          hFlush waiting
          demand <- exact waiting 161
          body <- readFrame waiting
          let expected = if scenario == RearmSource then sourcePayload "demand" else "demand"
          unless (demand == BS.singleton 4 <> header <> put64 3 <> put64 1 && body == expected)
            (fail "first lane did not issue the blocking demand")
          -- Leave the native callback unanswered. A sibling must finish while
          -- it waits, and cancellation must join it without closing this peer.
        begin sibling siblingId
        if scenario == FailRelease then do
          BS.hPut sibling (BS.singleton 1 <> frame "." <> frame "release-failure")
          hFlush sibling
          -- The failure is fatal without an END or control command. The
          -- child checks that the blocked lane released before unwinding.
          waitForProcess child >>= \status -> unless (status == ExitSuccess) (fail "shared release was not settled")
        else do
          response sibling "sibling"
          checkOwner 0 siblingId 1
          let cancel = BS.reverse (put32 1)
          BS.hPut control cancel
          hFlush control
          exact confirmation 4 >>= \ack -> unless (ack == cancel) (fail "wrong cancellation acknowledgement")
          response sibling "after"
          checkOwner 0 siblingId 2
          begin rearmed freshId
          response rearmed "rearmed"
          checkOwner 1 freshId 1
          exchange rearmed (BS.singleton 0)
          exchange sibling (BS.singleton 0)
          hClose control
          waitForProcess child >>= \status -> unless (status == ExitSuccess) (fail "shared worker failed")
      maybe (fail "sibling blocked on unrelated compilation or cancellation") pure result
