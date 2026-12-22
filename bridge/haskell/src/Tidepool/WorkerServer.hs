{-# LANGUAGE ScopedTypeVariables #-}

-- | Framed request completion. Rust owns processes, deadlines and retirement;
-- this owner retains the protocol channels independently of redirected globals.
module Tidepool.WorkerServer
  ( WorkerResponse(..), RequestHandler, runWorkerLoop, runConcurrentWorkerLoop, runDirectRequest
  , NativeDemandExchange, NativeDemandReply(..), exchangeNativeDemand, requireNativeDemandOwner
  , SourceDemandBorrow, borrowSourceDemand, exchangeSourceDemand
  ) where

import Control.Exception (Exception, SomeException, bracket, bracketOnError, fromException, evaluate, mask, throwIO, try, finally, onException)
import Control.Concurrent (ThreadId, myThreadId, isCurrentThreadBound, MVar, newMVar, withMVar, forkFinally, killThread, newEmptyMVar, readMVar, putMVar, swapMVar)
import Control.Concurrent.Chan (newChan, readChan, writeChan)
import GHC.Conc (getNumCapabilities, threadCapability)
import qualified Codec.CBOR.Decoding as D
import Codec.CBOR.Read (deserialiseFromBytes)
import qualified Data.ByteString.Lazy as BL
import Data.IORef (IORef, newIORef, readIORef, writeIORef, atomicModifyIORef', modifyIORef')
import Control.Monad (unless, when, void, forM)
import Data.Bits ((.|.), shiftL, shiftR)
import qualified Data.ByteString as BS
import qualified Data.ByteString.Char8 as BSC
import qualified Data.Text as T
import qualified Data.Text.Encoding as TE
import qualified Data.Text.Encoding.Error as TEE
import qualified Data.Text.Lazy as LT
import qualified Data.Text.Lazy.Encoding as LTE
import Data.Word (Word32, Word64)
import qualified GHC.Stats as RTS
import GHC.Clock (getMonotonicTimeNSec)
import System.Environment (lookupEnv, getEnv)
import System.Posix.IO (fdToHandle, setFdOption, FdOption(CloseOnExec, NonBlockingRead))
import Text.Read (readMaybe)
import Data.List (nub)
import Foreign.C.Types (CInt(..))
import Foreign.C.Error (throwErrnoIfMinus1Retry)
import Foreign.Ptr (Ptr, nullPtr)
import System.Directory (getTemporaryDirectory, removeFile)
import System.Exit (ExitCode(..))
import System.IO
  ( BufferMode(NoBuffering), hSetBuffering, hSetBinaryMode, Handle, IOMode(ReadMode), SeekMode(AbsoluteSeek), hClose, hFileSize, hFlush, hSeek, openTempFile
  , openBinaryFile, withBinaryFile, hPutStrLn, stderr, stdin, stdout )
import System.Mem (performMajorGC)
import System.Posix.Process (getProcessID)
import System.Posix.Types (ProcessID)
import Tidepool.DiagJson (Diag(..), DiagSeverity(..), ReportOutcome(..), renderDiagsJson)
import Tidepool.ExtractRequest (EnsureExactInputsOutcome(..), encodeEnsureExactInputsOutcomeWithin, maxWorkerArgvBytes)
import Tidepool.ExtractUtil (boundedUtf8, trySynchronous)
import Tidepool.Logging (Logger, withCompilerDiagnostics, LogLevel(LogDebug), LogValue(LogBool, LogInteger, LogWord), readLogger, loggerEnabled, logEventTo)
import Tidepool.RequestCompletion
import Tidepool.WorkerDiagnostics (CaptureAssessment(..), renderCompletion)
import GHC.IO.Handle (hDuplicate, hDuplicateTo)

data WorkerResponse
  = DiagnosticResponse [Diag]
  | ExactInputsResponse EnsureExactInputsOutcome

type RequestHandler = PhaseSink -> Maybe NativeDemandExchange -> FilePath -> BS.ByteString
  -> IO (Completion WorkerResponse)

-- The active handler owns these channels and state. Correlation bytes grant no
-- compiler authority; the bound request checks them against its actual inputs.
data NativeDemandExchange = NativeDemandExchange !BS.ByteString !ThreadId !Handle !Handle
  !(IORef NativeRequestState) !(MVar ())

-- Only the wire gate reads or changes request state. Accounting survives every
-- transition, including interrupted transport; exception cleanup never restores
-- a prior Ready state.
data NativeRequestState
  = Ready !NativeAccounting
  | SemanticallyRefused !NativeAccounting !BS.ByteString
  | TransportBroken !NativeAccounting
  | Closed !NativeAccounting

data NativeAccounting = NativeAccounting
  { demandSequence :: !Word64
  , demandStage :: !(Maybe Word64)
  , demandSpent :: !Integer
  , sourceStage :: !(Maybe Word64)
  }

-- Issued only on the request handler. Compiler tasks borrow SOURCE observation
-- at this fixed stage; executable acquisition still requires the handler.
data SourceDemandBorrow = SourceDemandBorrow !NativeDemandExchange !Word64

data NativeDemandReply = NativeResolved BS.ByteString | NativeRefused BS.ByteString

data NativeDemandAccessFailure
  = NativeDemandClosed
  | NativeDemandWrongThread !ThreadId !ThreadId
  | NativeDemandSuccessfulTerminalAfterRefusal
  deriving (Show)

instance Exception NativeDemandAccessFailure

requestAccounting :: NativeRequestState -> NativeAccounting
requestAccounting state = case state of
  Ready accounting -> accounting
  SemanticallyRefused accounting _ -> accounting
  TransportBroken accounting -> accounting
  Closed accounting -> accounting

requireNativeHandler :: NativeDemandExchange -> IO ()
requireNativeHandler (NativeDemandExchange _ issuing _ _ _ _) = do
  actual <- myThreadId
  unless (actual == issuing) (throwIO (NativeDemandWrongThread issuing actual))

requireNativeActive :: NativeRequestState -> IO NativeAccounting
requireNativeActive state = case state of
  Ready accounting -> pure accounting
  SemanticallyRefused accounting _ -> pure accounting
  _ -> throwIO NativeDemandClosed

requireNativeDemandOwner :: NativeDemandExchange -> BS.ByteString -> BS.ByteString -> BS.ByteString -> IO ()
requireNativeDemandOwner exchange@(NativeDemandExchange header _ _ _ state gate) admission world inputs =
  withMVar gate $ \_ -> do
    requireNativeHandler exchange
    _ <- readIORef state >>= requireNativeActive
    unless (BS.length admission == 32 && BS.length world == 32 && BS.length inputs == 32
        && BS.take 96 (BS.drop 40 header) == admission <> world <> inputs) $
      fail "worker: native demand owner differs from admitted World inputs"

exchangeNativeDemand :: NativeDemandExchange -> Word64 -> BS.ByteString -> IO NativeDemandReply
exchangeNativeDemand exchange@(NativeDemandExchange _ _ _ _ _ gate) stage payload =
  withMVar gate $ \_ -> do
    requireNativeHandler exchange
    exchangeDemandLocked exchange stage payload

borrowSourceDemand :: NativeDemandExchange -> Word64 -> IO SourceDemandBorrow
borrowSourceDemand exchange@(NativeDemandExchange _ _ _ _ state gate) stage =
  withMVar gate $ \_ -> do
    requireNativeHandler exchange
    current <- readIORef state
    accounting <- requireNativeActive current
    when (maybe False (> stage) (sourceStage accounting)
        || maybe False (> stage) (demandStage accounting)) $
      fail "worker: SOURCE borrow stage regressed"
    let borrowed = accounting { sourceStage = Just stage }
    writeIORef state $ case current of
      SemanticallyRefused _ reply -> SemanticallyRefused borrowed reply
      _ -> Ready borrowed
    pure (SourceDemandBorrow exchange stage)

exchangeSourceDemand :: SourceDemandBorrow -> BS.ByteString -> IO NativeDemandReply
exchangeSourceDemand (SourceDemandBorrow exchange@(NativeDemandExchange _ _ _ _ state gate) stage) payload =
  withMVar gate $ \_ -> do
    current <- readIORef state
    accounting <- requireNativeActive current
    unless (sourceStage accounting == Just stage) (throwIO NativeDemandClosed)
    -- Even after refusal the borrowed capability cannot acquire native inputs.
    -- Full semantic decoding remains with the existing dependency owner.
    case deserialiseFromBytes sourceEnvelope (BL.fromStrict (BS.take 64 payload)) of
      Left _ -> fail "worker: SOURCE borrow requires a SOURCE dependency query"
      Right _ -> pure ()
    exchangeDemandLocked exchange stage payload
  where
    sourceEnvelope = do
      count <- D.decodeListLen
      label <- D.decodeString
      origin <- D.decodeWord64
      unless (count == 3 && label == T.pack "TPDEPENDENCYQUERY1" && origin == 0)
        (fail "not a SOURCE query")

-- Callers authorize before entering here. The gate covers validation, local
-- refusal replay, reservation, complete frame exchange and commit.
exchangeDemandLocked :: NativeDemandExchange -> Word64 -> BS.ByteString -> IO NativeDemandReply
exchangeDemandLocked (NativeDemandExchange header _ input protocol state _) stage payload = mask $ \restore -> do
  current <- readIORef state
  accounting <- requireNativeActive current
  when (maybe False (> stage) (demandStage accounting)) $
    fail "worker: native demand stage regressed"
  case current of
    SemanticallyRefused _ reply -> do
      writeIORef state (SemanticallyRefused (accounting { demandStage = Just stage }) reply)
      pure (NativeRefused reply)
    _ -> do
      let charged = demandSpent accounting + 331 + toInteger (BS.length payload)
      when (demandSequence accounting == maxBound || charged > maxResponsePayloadBytes) $
        fail "worker: invalid or over-budget native demand"
      let number = demandSequence accounting + 1
          reserved = accounting { demandSequence = number, demandStage = Just stage, demandSpent = charged }
          remaining = maxResponsePayloadBytes - charged
      -- Reserve before any interruptible IO; every exception below poisons this
      -- exact reservation before a queued borrower can acquire the gate.
      writeIORef state (Ready reserved)
      (outcome, count, body) <- restore (do
        BS.hPut protocol (BS.singleton 4 <> header <> putU64LE stage <> putU64LE number <> frame payload)
        hFlush protocol
        replyHeader <- hGetExactly input 162
        unless (BS.index replyHeader 0 == 5 && BS.take 144 (BS.drop 1 replyHeader) == header
            && getU64LE (BS.take 8 (BS.drop 145 replyHeader)) == stage
            && getU64LE (BS.take 8 (BS.drop 153 replyHeader)) == number) $
          fail "worker: native reply does not match the outstanding demand"
        let outcome = BS.index replyHeader 161
        unless (outcome == 0 || outcome == 1) (fail "worker: invalid native reply outcome")
        count <- getU32LE <$> hGetExactly input 4
        when (toInteger count > remaining) (fail "worker: native reply exceeds response budget")
        body <- hGetExactly input (fromIntegral count)
        pure (outcome, count, body))
        `onException` writeIORef state (TransportBroken reserved)
      let committed = reserved { demandSpent = charged + toInteger count }
      writeIORef state (if outcome == 0 then Ready committed else SemanticallyRefused committed body)
      pure (if outcome == 0 then NativeResolved body else NativeRefused body)

-- Capture cleanup must still close/remove its files after malformed exchange
-- framing poisoned the channel. This observation does not authorize a response.
nativeCaptureBudget :: NativeDemandExchange -> IO Integer
nativeCaptureBudget (NativeDemandExchange _ _ _ _ state gate) = withMVar gate $ \_ -> do
  accounting <- requestAccounting <$> readIORef state
  pure (max 0 (maxResponsePayloadBytes - demandSpent accounting))

-- Compiler tasks have settled before borrowing is revoked. Render first, then
-- admit the final ExitCode; a successful body can still render as a failure.
withNativeTerminal :: Maybe NativeDemandExchange -> IO ()
  -> (Integer -> IO (ExitCode, BS.ByteString, BS.ByteString))
  -> ((ExitCode, BS.ByteString, BS.ByteString) -> IO a) -> IO a
withNativeTerminal Nothing _ render write = render maxResponsePayloadBytes >>= write
withNativeTerminal (Just exchange@(NativeDemandExchange _ _ _ _ state gate)) poisoned render write =
  withMVar gate $ \_ -> mask $ \restore -> do
    requireNativeHandler exchange
    current <- readIORef state
    let accounting = (requestAccounting current) { sourceStage = Nothing }
        close = do
          settled <- readIORef state
          case settled of
            TransportBroken _ -> pure ()
            _ -> writeIORef state (Closed accounting)
    case current of
      TransportBroken _ -> poisoned >> throwIO NativeDemandClosed
      Closed _ -> throwIO NativeDemandClosed
      _ -> do
        writeIORef state $ case current of
          SemanticallyRefused _ reply -> SemanticallyRefused accounting reply
          _ -> Ready accounting
        (do
          rendered@(code,_,_) <- restore (render (max 0 (maxResponsePayloadBytes - demandSpent accounting)))
          case current of
            SemanticallyRefused _ _ | code == ExitSuccess ->
              throwIO NativeDemandSuccessfulTerminalAfterRefusal
            _ -> pure ()
          restore (write rendered) `onException` writeIORef state (TransportBroken accounting))
          `finally` close

closeNativeExchange :: NativeDemandExchange -> IO ()
closeNativeExchange (NativeDemandExchange _ _ _ _ state gate) =
  withMVar gate $ \_ -> do
    accounting <- requestAccounting <$> readIORef state
    writeIORef state (Closed (accounting { sourceStage = Nothing }))


data OutputChannels = OutputChannels Handle Handle

data CaptureOutcome
  = Captured BS.ByteString BS.ByteString
  | RejectedCapture CaptureRejection
  | UnavailableCapture

data CaptureRejection = CaptureRejection
  { rejectionReason :: CaptureRejectionReason
  , rejectionBudgetRemainingBytes :: Integer
  , rejectionStdoutBytes :: Integer
  , rejectionStderrBytes :: Integer
  , rejectionSample :: Maybe CapturedStderrSample
  }

data CaptureRejectionReason = CapturePayloadExceeded | CaptureLengthsChanged | CaptureDiagnosticsExceeded
  deriving Eq

data CapturedStderrSample = CapturedStderrSample
  { sampleObservedStdoutBytes :: Integer
  , sampleObservedStderrBytes :: Integer
  , sampleHead :: BS.ByteString
  , sampleTailOffset :: Integer
  , sampleTail :: BS.ByteString
  }

withOutputChannels :: (OutputChannels -> IO a) -> IO a
withOutputChannels use = do
  completed <- withCompletionRelease CaptureClose (hDuplicate stdout) hClose $ \out ->
    withCompletionRelease CaptureClose (hDuplicate stderr) hClose $ \err ->
      captureCompletion (use (OutputChannels out err))
  case completionAsync completed of
    Just failure -> throwIO failure
    Nothing -> finishCompletion completed

-- The callback's GHC scope must release before END is acknowledged. Unsafe
-- request cleanup sends one diagnostic response, then unwinds that same scope.
runWorkerLoop :: ((RequestHandler -> IO ()) -> IO ()) -> IO ()
runWorkerLoop withTransaction = withOutputChannels $ \channels -> do
  runtime <- workerLog
  runLane runtime SerialLane stdin channels withTransaction

data Lane = SerialLane | SharedLane Int

-- Resolve process-wide diagnostics before starting any lanes. Replacement
-- threads reuse the same settings and collect their own capability at emission.
data WorkerLog = WorkerLog !Logger !ProcessID

workerLog :: IO WorkerLog
workerLog = WorkerLog <$> readLogger "worker_response" <*> getProcessID

runLane :: WorkerLog -> Lane -> Handle -> OutputChannels -> ((RequestHandler -> IO ()) -> IO ()) -> IO ()
runLane (WorkerLog logger pid) lane input channels@(OutputChannels protocol diagnostics) withTransaction = do
  let laneFields = case lane of
        SerialLane -> []
        SharedLane index -> [("worker_lane", LogInteger (fromIntegral index))]
  -- Captured diagnostics travel in the response itself. Keep progress on
  -- the retained handle so a blocked pipe cannot hide the last boundary.
  let progress owner request event bytes = when (loggerEnabled logger LogDebug) $ do
        bound <- isCurrentThreadBound
        (capability, _) <- myThreadId >>= threadCapability
        enabled <- getNumCapabilities
        logEventTo diagnostics logger LogDebug event
          ([ ("worker_pid", LogInteger (fromIntegral pid))
           , ("bound_thread", LogBool bound)
           , ("capability", LogInteger (fromIntegral capability))
           , ("enabled_capabilities", LogInteger (fromIntegral enabled))
           , owner
           , ("request_ordinal", LogWord request)
           ] ++ laneFields ++ [("frame_bytes", LogInteger (fromIntegral size)) | Just size <- [bytes]])
        void (trySynchronous (hFlush diagnostics))
      begin expected action = do
        command <- BS.hGet input 1
        unless (BS.null command) $ do
          unless (BS.head command == expected) $
            fail ("worker: unknown transaction command " ++ show (BS.head command))
          action
      run owner afterEnd = do
        ended <- newIORef False
        withTransaction (serveTransaction (progress owner) ended)
        orderlyEnd <- readIORef ended
        when orderlyEnd afterEnd
        BS.hPut protocol (BS.singleton 1)
        hFlush protocol
  case lane of
    SerialLane -> do
      gcDiagnostic <- (== Just "1") <$> lookupEnv "TIDEPOOL_TRANSACTION_GC_DIAGNOSTIC"
      let serial !ordinal = begin 1 $ do
            run ("transaction_ordinal", LogWord ordinal) $
              when gcDiagnostic (void (trySynchronous (observeTransactionGc diagnostics ordinal)))
            serial (ordinal + 1)
      serial 1
    SharedLane _ -> do
      -- Cancellation can retire a socket before its BEGIN is consumed.
      -- The daemon-issued identity survives those gaps and sibling traffic.
      let shared = begin 2 $ do
            admission <- getU64LE <$> hGetExactly input 8
            when (admission == 0) (fail "worker: invalid shared admission")
            run ("admission_id", LogWord admission) (pure ())
            shared
      shared
  where
    serveTransaction progress ended handler = do
      BS.hPut protocol (BS.singleton 1)
      hFlush protocol
      requests progress ended handler (1 :: Word64)
    requests progress ended handler !ordinal = do
      command <- hGetExactly input 1
      let next = requests progress ended handler (ordinal + 1)
      case BS.head command of
        0 -> writeIORef ended True
        1 -> serve Nothing >> next
        6 -> do
          header <- hGetExactly input 144
          unless (BS.take 8 header == BSC.pack "TPNDX001") (fail "worker: invalid native exchange header")
          thread <- myThreadId
          state <- newIORef (Ready (NativeAccounting 0 Nothing 0 Nothing))
          gate <- newMVar ()
          let exchange = NativeDemandExchange header thread input protocol state gate
          (serve (Just exchange) `finally` closeNativeExchange exchange)
          next
        other -> throwIO (userError ("worker: unknown request command " ++ show other))
      where
        serve native = do
          cwd <- hGetFrame input maxWorkerArgvBytes
          payload <- hGetFrame input (maxWorkerArgvBytes - BS.length cwd)
          let captureBudget = maybe (pure maxResponsePayloadBytes) nativeCaptureBudget native
          let action = handler (phaseSink channels) native (decodeText cwd) payload
          (completed, captured) <- case lane of
            SerialLane -> captureOutputWithin captureBudget channels action
            SharedLane _ -> capturePrivate captureBudget action
          withNativeTerminal native
            (finishCompletion completed >> fail "worker: native exchange poisoned")
            (\budget -> do
              rendered@(_, out, err) <- renderCapturedWithin budget channels completed captured
              when (toInteger (BS.length out) + toInteger (BS.length err) > budget) $
                fail "worker: terminal response exceeds cumulative native exchange budget"
              pure rendered) $ \(code, out, err) -> do
            emitPhase (phaseSink channels) WritingResponse
            progress ordinal "encode_started" Nothing
            packet <- evaluate (maybe BS.empty (const (BS.singleton 0)) native
              <> encodeResponse (exitCodeToInt code) out err)
            let mark event = progress ordinal event (Just (BS.length packet))
            mark "encoded"
            BS.hPut protocol packet
            mark "put_returned"
            hFlush protocol
            mark "flush_returned"
            emitPhase (phaseSink channels) ResponseWritten
            unless (null (completionFailures completed)) $
              finishCompletion completed >> pure ()
            case captured of
              UnavailableCapture -> finishCompletion completed >> fail "worker capture unavailable"
              _ -> pure ()

-- The END command has settled every request and released its compiler scope.
-- This experiment measures the cost of a forced major collection before the
-- worker acknowledges END. An orderly END may include refused request results.
observeTransactionGc :: Handle -> Word64 -> IO ()
observeTransactionGc diagnostics ordinal = do
  pid <- getProcessID
  enabled <- RTS.getRTSStatsEnabled
  if not enabled then
    hPutStrLn diagnostics ("tidepool-transaction-gc-v1 worker_pid=" ++ show pid
      ++ " transaction_ordinal=" ++ show ordinal
      ++ " boundary=orderly_end rts=unavailable gc=not_run")
  else do
    before <- RTS.getRTSStats
    let beforeGc = if RTS.gcs before == 0 then Nothing else Just (RTS.gc before)
    rssBefore <- readWorkerRssBytes
    wallBefore <- getMonotonicTimeNSec
    performMajorGC
    wallAfter <- getMonotonicTimeNSec
    after <- RTS.getRTSStats
    let afterGc = if RTS.gcs after == 0 then Nothing else Just (RTS.gc after)
    rssAfter <- readWorkerRssBytes
    hPutStrLn diagnostics ("tidepool-transaction-gc-v1 worker_pid=" ++ show pid
      ++ " transaction_ordinal=" ++ show ordinal
      ++ " boundary=orderly_end rts=enabled gc=forced_major"
      ++ " gc_wall_ns=" ++ show (wallAfter - wallBefore)
      ++ " gc_cpu_ns=" ++ show (RTS.gc_cpu_ns after - RTS.gc_cpu_ns before)
      ++ " gc_elapsed_ns=" ++ show (RTS.gc_elapsed_ns after - RTS.gc_elapsed_ns before)
      ++ " gcs_before=" ++ show (RTS.gcs before)
      ++ " gcs_after=" ++ show (RTS.gcs after)
      ++ " major_gcs_before=" ++ show (RTS.major_gcs before)
      ++ " major_gcs_after=" ++ show (RTS.major_gcs after)
      ++ " allocated_bytes_before=" ++ show (RTS.allocated_bytes before)
      ++ " allocated_bytes_after=" ++ show (RTS.allocated_bytes after)
      ++ " max_live_bytes_before=" ++ show (RTS.max_live_bytes before)
      ++ " max_live_bytes_after=" ++ show (RTS.max_live_bytes after)
      ++ observed "worker_rss_bytes_before" rssBefore
      ++ observed "worker_rss_bytes_after" rssAfter
      ++ observed "last_gc_gen_before" (RTS.gcdetails_gen <$> beforeGc)
      ++ observed "last_gc_gen_after" (RTS.gcdetails_gen <$> afterGc)
      ++ observed "last_gc_live_bytes_before" (RTS.gcdetails_live_bytes <$> beforeGc)
      ++ observed "last_gc_live_bytes_after" (RTS.gcdetails_live_bytes <$> afterGc)
      ++ observed "last_gc_mem_in_use_bytes_before" (RTS.gcdetails_mem_in_use_bytes <$> beforeGc)
      ++ observed "last_gc_mem_in_use_bytes_after" (RTS.gcdetails_mem_in_use_bytes <$> afterGc))
  hFlush diagnostics
  where
    observed name value = " " ++ name ++ "=" ++ maybe "unavailable" show value

-- Linux RSS is independently observed with a bounded read. It is diagnostic
-- only; the Rust daemon still owns admission and rotation from its own /proc read.
readWorkerRssBytes :: IO (Maybe Integer)
readWorkerRssBytes = do
  result <- trySynchronous $ withBinaryFile "/proc/self/status" ReadMode (`BS.hGet` 8192)
  pure $ case result of
    Left _ -> Nothing
    Right bytes -> case
      [ kib * 1024
      | line <- lines (BSC.unpack bytes)
      , ["VmRSS:", number, "kB"] <- [words line]
      , [(kib, "")] <- [reads number]
      ] of
        value : _ -> Just value
        [] -> Nothing

-- Direct CLI shares capture, release assessment and terminal rendering with the
-- framed owner. Main's callback includes its outer compiler-scope release.
runDirectRequest :: (PhaseSink -> IO (Completion WorkerResponse)) -> IO ExitCode
runDirectRequest action = withOutputChannels $ \channels@(OutputChannels out err) -> do
  (completed, captured) <- captureOutput channels (action (phaseSink channels))
  (code, machine, human) <- renderCaptured channels completed captured
  emitPhase (phaseSink channels) WritingResponse
  BS.hPut out machine
  BS.hPut err human
  hFlush out
  hFlush err
  emitPhase (phaseSink channels) ResponseWritten
  pure code

phaseSink :: OutputChannels -> PhaseSink
phaseSink (OutputChannels _ diagnostics) phase = do
  BSC.hPutStrLn diagnostics (BSC.pack ("tidepool-request-phase-v1 " ++ show phase))
  hFlush diagnostics

hGetFrame :: Handle -> Int -> IO BS.ByteString
hGetFrame handle remaining = do
  len <- getU32LE <$> hGetExactly handle 4
  when (len > fromIntegral remaining) (fail "worker: request exceeds frame limit")
  hGetExactly handle (fromIntegral len)

hGetExactly :: Handle -> Int -> IO BS.ByteString
hGetExactly handle count = go count []
  where
    go 0 chunks = pure (BS.concat (reverse chunks))
    go remaining chunks = do
      bytes <- BS.hGet handle remaining
      if BS.null bytes
        then throwIO (userError "worker: truncated frame")
        else go (remaining - BS.length bytes) (bytes : chunks)

putU32LE :: Word32 -> BS.ByteString
putU32LE value = BS.pack
  [ fromIntegral (value `shiftR` 0)
  , fromIntegral (value `shiftR` 8)
  , fromIntegral (value `shiftR` 16)
  , fromIntegral (value `shiftR` 24)
  ]

getU32LE :: BS.ByteString -> Word32
getU32LE bytes =
      fromIntegral (BS.index bytes 0)
  .|. (fromIntegral (BS.index bytes 1) `shiftL` 8)
  .|. (fromIntegral (BS.index bytes 2) `shiftL` 16)
  .|. (fromIntegral (BS.index bytes 3) `shiftL` 24)

putU64LE :: Word64 -> BS.ByteString
putU64LE value = BS.pack [fromIntegral (value `shiftR` (8 * offset)) | offset <- [0..7]]

getU64LE :: BS.ByteString -> Word64
getU64LE bytes = foldr (.|.) 0
  [fromIntegral (BS.index bytes offset) `shiftL` (8 * offset) | offset <- [0..7]]

frame :: BS.ByteString -> BS.ByteString
frame bytes = putU32LE (fromIntegral (BS.length bytes)) <> bytes

encodeResponse :: Int -> BS.ByteString -> BS.ByteString -> BS.ByteString
encodeResponse code out err =
  putU32LE (fromIntegral code) <> frame out <> frame err

decodeText :: BS.ByteString -> String
decodeText = T.unpack . TE.decodeUtf8With TEE.lenientDecode

captureOutput :: OutputChannels -> IO (Completion WorkerResponse) -> IO (Completion WorkerResponse, CaptureOutcome)
captureOutput = captureOutputWithin (pure maxResponsePayloadBytes)

captureOutputWithin :: IO Integer -> OutputChannels -> IO (Completion WorkerResponse) -> IO (Completion WorkerResponse, CaptureOutcome)
captureOutputWithin remaining channels action = mask $ \restore -> do
  opened <- try $ do
    directory <- getTemporaryDirectory
    openTempFile directory "tidepool-worker-stdout.txt"
  case opened of
    Left (failure :: SomeException) -> do
      completed <- captureCompletion (throwIO failure)
      pure (completed, UnavailableCapture)
    Right (outPath, outHandle) -> do
      openedErr <- try $ do
        directory <- getTemporaryDirectory
        openTempFile directory "tidepool-worker-stderr.txt"
      case openedErr of
        Left (failure :: SomeException) -> do
          completed <- captureCompletion (throwIO failure)
          failures <- attemptReleases [(CaptureClose, hClose outHandle), (CaptureRemove, removeFile outPath)]
          pure (appendCleanupFailures completed failures, UnavailableCapture)
        Right (errPath, errHandle) -> do
          completed <- flattenCompletion <$> captureCompletion (restore $ do
            hDuplicateTo outHandle stdout
            hDuplicateTo errHandle stderr
            action)
          restored <- observedRelease channels OutputRestore (restoreOutput channels)
          closed <- observedRelease channels CaptureClose $
            attemptReleases [(CaptureClose, hClose outHandle), (CaptureClose, hClose errHandle)]
          readStart <- attemptReleases
            [(CaptureRead, emitPhase (phaseSink channels) (CleanupStarted CaptureRead))]
          readResult <- flattenCompletion <$> captureCompletion (do
            budget <- remaining
            readCapturedResponse budget outPath errPath)
          readEnd <- attemptReleases
            [(CaptureRead, emitPhase (phaseSink channels) (CleanupFinished CaptureRead))]
          removed <- observedRelease channels CaptureRemove $
            attemptReleases [(CaptureRemove, removeFile outPath), (CaptureRemove, removeFile errPath)]
          let failures = restored ++ closed ++ readStart ++ asCleanupFailures CaptureRead readResult ++ readEnd ++ removed
              captured = case completionResult readResult of
                BodySucceeded result -> result
                _ -> UnavailableCapture
          pure (appendCleanupFailures completed failures, captured)

-- Observation is part of this release assessment, but cannot suppress any
-- actual release operation, including when its diagnostic channel is canceled.
observedRelease :: OutputChannels -> CleanupStage -> IO [CleanupFailure] -> IO [CleanupFailure]
observedRelease channels stage action = do
  started <- attemptReleases [(stage, emitPhase (phaseSink channels) (CleanupStarted stage))]
  completed <- captureCompletion action
  finished <- attemptReleases [(stage, emitPhase (phaseSink channels) (CleanupFinished stage))]
  pure (started ++ case completionResult completed of
    BodySucceeded failures -> failures ++ completionFailures completed ++ finished
    _ -> asCleanupFailures stage completed ++ finished)

restoreOutput :: OutputChannels -> IO [CleanupFailure]
restoreOutput (OutputChannels out err) = attemptReleases
  [ (OutputRestore, hFlush stdout), (OutputRestore, hFlush stderr)
  , (OutputRestore, hDuplicateTo out stdout), (OutputRestore, hDuplicateTo err stderr)
  ]

renderCaptured :: OutputChannels -> Completion WorkerResponse -> CaptureOutcome -> IO (ExitCode, BS.ByteString, BS.ByteString)
renderCaptured = renderCapturedWithin maxResponsePayloadBytes

renderCapturedWithin :: Integer -> OutputChannels -> Completion WorkerResponse -> CaptureOutcome -> IO (ExitCode, BS.ByteString, BS.ByteString)
renderCapturedWithin budget channels completed captured = do
  case completionAsync completed of
    Just failure -> throwIO failure
    Nothing -> pure ()
  emitPhase (phaseSink channels) RenderingResponse
  case captured of
    Captured capturedOut capturedErr -> do
      let remaining = budget - byteLength capturedOut - byteLength capturedErr
      (code, diagnostics, human) <- renderCompletion (fmap responseDiagnostics completed) CaptureComplete
      -- Only a successful typed body with complete capture supplies control
      -- data. Captured stdout remains diagnostic text on the human channel.
      let machine = case (code, completionResult completed) of
            (ExitSuccess, BodySucceeded (ExactInputsResponse outcome)) ->
              encodeEnsureExactInputsOutcomeWithin remaining outcome
            _ -> boundedUtf8 remaining diagnostics
          rendered = do
            out <- machine
            debug <- boundedUtf8 (remaining - byteLength out) human
            pure (code, out, capturedOut <> capturedErr <> debug)
      case rendered of
        Just response -> pure response
        Nothing -> renderRejectedWithin budget completed (Just (CaptureRejection
          CaptureDiagnosticsExceeded
          budget (byteLength capturedOut) (byteLength capturedErr)
          (Just (sampleCapturedStderr budget capturedOut capturedErr))))
    RejectedCapture rejection -> renderRejectedWithin budget completed (Just rejection)
    UnavailableCapture -> renderRejectedWithin budget completed Nothing

byteLength :: BS.ByteString -> Integer
byteLength = toInteger . BS.length

captureRejectionMessage :: CaptureRejection -> String
captureRejectionMessage rejection = reason
  ++ " (stdout_bytes=" ++ show (rejectionStdoutBytes rejection)
  ++ ", stderr_bytes=" ++ show (rejectionStderrBytes rejection)
  ++ ", capture_truncated=true)"
  where
    reason = case rejectionReason rejection of
      CapturePayloadExceeded -> "compiler response capture exceeds " ++ show maxResponsePayloadBytes
        ++ " bytes remaining=" ++ show (rejectionBudgetRemainingBytes rejection)
      CaptureLengthsChanged -> "compiler response capture changed while being read"
      CaptureDiagnosticsExceeded -> "compiler response diagnostics exceed " ++ show maxResponsePayloadBytes
        ++ " bytes remaining=" ++ show (rejectionBudgetRemainingBytes rejection)

renderRejectedWithin :: Integer -> Completion WorkerResponse -> Maybe CaptureRejection
  -> IO (ExitCode, BS.ByteString, BS.ByteString)
renderRejectedWithin budget completed rejection = do
  let assessment = maybe CaptureUnavailable (CaptureBudgetRejected . captureRejectionMessage) rejection
  (_, diagnostics, human) <- renderCompletion (fmap responseDiagnostics completed) assessment
  let compact = renderDiagsJson ReportWorkerFailure [Diag Nothing DiagError
        ("compiler failure diagnostics truncated; " ++ maybe "capture unavailable" captureRejectionMessage rejection)] ++ "\n"
      minimal = renderDiagsJson ReportWorkerFailure [] ++ "\n"
      -- Failure framing is still possible when no payload bytes remain. Never
      -- exceed the actual exchange allowance merely to report its exhaustion.
      machine = firstEncoded [diagnostics,compact,minimal]
      firstEncoded [] = BS.empty
      firstEncoded (candidate:rest) = maybe (firstEncoded rest) id (boundedUtf8 budget candidate)
      humanBytes = diagnosticPrefixWithin (max 0 (budget - byteLength machine)) human
      sampleBudget = max 0 (budget - byteLength machine - byteLength humanBytes)
      sample = maybe BS.empty (renderRejectedStderr sampleBudget) rejection
  pure (ExitFailure 1, machine, sample <> humanBytes)

diagnosticPrefixWithin :: Integer -> String -> BS.ByteString
diagnosticPrefixWithin budget text = case boundedUtf8 budget text of
  Just bytes -> bytes
  Nothing -> case filter ((<= budget) . byteLength)
      ["\n[compiler failure diagnostics truncated]\n", "capture_truncated=true\n", "truncated\n"] of
    marker:_ -> BL.toStrict (BL.take (fromInteger (budget - byteLength marker))
      (LTE.encodeUtf8 (LT.pack text))) <> marker
    [] -> BS.empty

-- This is an evidence retention budget, not a limit on valid compiler output.
-- Keep at most 32 KiB at each end, leaving up to 4 KiB for failure diagnostics
-- before reading. Small exchange allowances reserve half instead.
rejectedStderrReadBudget :: Integer -> Integer
rejectedStderrReadBudget budget = min 65536 (max 0 (budget - min 4096 (max 0 budget `div` 2)))

sampleCapturedStderr :: Integer -> BS.ByteString -> BS.ByteString -> CapturedStderrSample
sampleCapturedStderr budget out err =
  let count = min (byteLength err) (rejectedStderrReadBudget budget)
      headCount = fromInteger ((count + 1) `div` 2)
      tailCount = fromInteger count - headCount
  in CapturedStderrSample (byteLength out) (byteLength err)
    (BS.take headCount err) (byteLength err - toInteger tailCount) (BS.drop (BS.length err - tailCount) err)

renderRejectedStderr :: Integer -> CaptureRejection -> BS.ByteString
renderRejectedStderr budget rejection = case rejectionSample rejection of
  Nothing -> BS.empty
  Just sampled -> render (min budget (byteLength (sampleHead sampled) + byteLength (sampleTail sampled)))
    where
      render count =
        let headCount0 = min (byteLength (sampleHead sampled)) ((count + 1) `div` 2)
            tailCount = min (byteLength (sampleTail sampled)) (count - headCount0)
            headCount = min (byteLength (sampleHead sampled)) (count - tailCount)
            headBytes = BS.take (fromInteger headCount) (sampleHead sampled)
            tailBytes = BS.drop (BS.length (sampleTail sampled) - fromInteger tailCount) (sampleTail sampled)
            tailOffset = sampleTailOffset sampled + byteLength (sampleTail sampled) - tailCount
            omitted = max 0 (max (rejectionStderrBytes rejection) (sampleObservedStderrBytes sampled) - headCount - tailCount)
            changed = rejectionReason rejection == CaptureLengthsChanged
              || rejectionStdoutBytes rejection /= sampleObservedStdoutBytes sampled
              || rejectionStderrBytes rejection /= sampleObservedStderrBytes sampled
            metadata = BSC.pack ("[compiler stderr sample budget_remaining_bytes=" ++ show (rejectionBudgetRemainingBytes rejection)
              ++ " stdout_bytes=" ++ show (rejectionStdoutBytes rejection)
              ++ " stderr_bytes=" ++ show (rejectionStderrBytes rejection)
              ++ " observed_stdout_bytes=" ++ show (sampleObservedStdoutBytes sampled)
              ++ " observed_stderr_bytes=" ++ show (sampleObservedStderrBytes sampled)
              ++ " head_bytes=" ++ show headCount ++ " tail_offset=" ++ show tailOffset
              ++ " tail_bytes=" ++ show tailCount ++ " retained_stderr_bytes=" ++ show (headCount + tailCount)
              ++ " omitted_stderr_bytes=" ++ show omitted
              ++ " capture_changed=" ++ (if changed then "true" else "false")
              ++ " truncated=" ++ (if omitted > 0 || changed then "true" else "false") ++ "]\n")
            separator = if tailOffset == headCount then BS.empty else "\n[compiler stderr tail]\n"
            bytes = metadata <> headBytes <> separator <> tailBytes <> "\n"
            excess = byteLength bytes - budget
        in if excess <= 0 then bytes else if count <= 0 then BS.empty
          else render (max 0 (count - excess))

responseDiagnostics :: WorkerResponse -> [Diag]
responseDiagnostics (DiagnosticResponse diagnostics) = diagnostics
responseDiagnostics (ExactInputsResponse (ExactInputsRejected cause)) =
  [Diag Nothing DiagError ("exact input acquisition rejected: " ++ show cause)]
responseDiagnostics (ExactInputsResponse _) = []

-- Shared with the Rust response decoder. Prepared/native products remain files;
-- exceeding this diagnostic budget is infrastructure failure, never truncation.
maxResponsePayloadBytes :: Integer
maxResponsePayloadBytes = 16777216

readCapturedResponse :: Integer -> FilePath -> FilePath -> IO (Completion CaptureOutcome)
readCapturedResponse budget outPath errPath =
  withCompletionRelease CaptureClose (openBinaryFile outPath ReadMode) hClose $ \outHandle ->
  withCompletionRelease CaptureClose (openBinaryFile errPath ReadMode) hClose $ \errHandle -> do
    observed <- captureCompletion $ do
      outSize <- hFileSize outHandle
      errSize <- hFileSize errHandle
      let rejected reason = RejectedCapture (CaptureRejection reason budget outSize errSize Nothing)
      if outSize + errSize > budget
        then pure (rejected CapturePayloadExceeded)
        else do
        -- Read only the measured lengths plus one growth sentinel per file.
        -- A concurrent inherited writer cannot force unbounded allocation or
        -- turn a partial captured response into successful typed data.
          out <- BS.hGet outHandle (fromInteger outSize)
          outExtra <- BS.hGet outHandle 1
          err <- BS.hGet errHandle (fromInteger errSize)
          errExtra <- BS.hGet errHandle 1
          finalOutSize <- hFileSize outHandle
          finalErrSize <- hFileSize errHandle
          if byteLength out /= outSize || not (BS.null outExtra)
              || byteLength err /= errSize || not (BS.null errExtra)
              || finalOutSize /= outSize || finalErrSize /= errSize
            then pure (rejected CaptureLengthsChanged)
            else pure (Captured out err)
    case completionResult observed of
      BodySucceeded (RejectedCapture rejection) -> do
        sampled <- captureCompletion (sampleStderrFile budget outHandle errHandle rejection)
        let actual = case completionResult sampled of
              BodySucceeded value -> Just value
              _ -> Nothing
        pure (appendCleanupFailures (fmap (const (RejectedCapture rejection {rejectionSample=actual})) observed)
          (asCleanupFailures CaptureRead sampled))
      _ -> pure observed

sampleStderrFile :: Integer -> Handle -> Handle -> CaptureRejection -> IO CapturedStderrSample
sampleStderrFile budget outHandle errHandle rejection = do
  let count = min (rejectionStderrBytes rejection) (rejectedStderrReadBudget budget)
      headCount = fromInteger ((count + 1) `div` 2)
      tailCount = fromInteger count - headCount
      tailOffset = rejectionStderrBytes rejection - toInteger tailCount
  headBytes <- if headCount == 0 then pure BS.empty else
    hSeek errHandle AbsoluteSeek 0 >> BS.hGet errHandle headCount
  tailBytes <- if tailCount == 0 then pure BS.empty else
    hSeek errHandle AbsoluteSeek tailOffset >> BS.hGet errHandle tailCount
  finalOutSize <- hFileSize outHandle
  finalErrSize <- hFileSize errHandle
  pure (CapturedStderrSample finalOutSize finalErrSize headBytes tailOffset tailBytes)

exitCodeToInt :: ExitCode -> Int
exitCodeToInt ExitSuccess = 0
exitCodeToInt (ExitFailure code) = code

foreign import ccall safe "accept" acceptLane :: CInt -> Ptr () -> Ptr () -> IO CInt

foreign import ccall unsafe "shutdown" shutdownLane :: CInt -> CInt -> IO CInt

data ActiveLane = ActiveLane
  { interruptLane :: IO ()
  , joinLane :: IO (Maybe RequestReleaseFailure)
  }

data WorkerEvent = CancelLane BS.ByteString | ControlStopped (Either SomeException ()) | ReleaseFailed

-- Cancellation retires a lane socket permanently so partial frames cannot
-- become another transaction. Rust queues a fresh connection
-- on the inherited private listener before sending the big-endian lane index.
-- The old lane must settle before its replacement can run.
runConcurrentWorkerLoop :: ((RequestHandler -> IO ()) -> IO ()) -> IO ()
runConcurrentWorkerLoop withTransaction = do
  runtime <- workerLog
  raw <- getEnv "TIDEPOOL_WORKER_FDS"
  rearm <- getEnv "TIDEPOOL_WORKER_REARM_FD"
  (fds,listener) <- case (readMaybe ("[" ++ raw ++ "]"),readMaybe rearm) of
    (Just values,Just fd) | not (null values), let allFds = fd:values
      , allFds == nub allFds && all validFd allFds -> pure (values,fd)
    _ -> fail "worker: invalid inherited lane descriptors"
  -- Only the retained control handle can acknowledge cancellation.
  bracket (hDuplicate stdout) hClose $ \control -> do
    hDuplicateTo stderr stdout
    setFdOption (fromIntegral listener) CloseOnExec True
    mask $ \restore -> do
      events <- newChan
      acquired <- newIORef []
      let readCommands = do
            command <- BS.hGet stdin 4
            unless (BS.null command) $ do
              unless (BS.length command == 4) (fail "worker: truncated cancellation")
              writeChan events (CancelLane command)
              readCommands
          launch lane fd = do
            let descriptor = fromIntegral (fd :: CInt)
            setFdOption descriptor CloseOnExec True
            -- A native exchange can block on either direction. Let GHC wait
            -- interruptibly without tearing down the socket ahead of cleanup.
            setFdOption descriptor NonBlockingRead True
            bracketOnError (fdToHandle descriptor) hClose $ \stream -> do
              hSetBinaryMode stream True
              hSetBuffering stream NoBuffering
              done <- newEmptyMVar
              open <- newMVar True
              let run = runLane runtime lane stream (OutputChannels stream stderr) withTransaction
                  close handle = swapMVar open False >> hClose handle
                  owned = withCompletionRelease CaptureClose (pure stream) close
                    (const (captureCompletion (restore run))) >>= finishCompletion
                  -- A release failure wakes the supervisor. Its evidence stays
                  -- on this lane, never thrown asynchronously into another join.
                  finish result = do
                    let failure = either fromException (const Nothing) result
                    putMVar done failure
                    case failure of
                      Just _ -> writeChan events ReleaseFailed
                      Nothing -> pure ()
              thread <- forkFinally owned finish
              -- Deliver cancellation before EOF can start normal release.
              -- Make may still be draining a SOURCE borrower blocked on this
              -- socket. Wake it before the join. The lock prevents shutdown
              -- racing descriptor reuse while the lane itself closes.
              let interrupt = do
                    killThread thread
                    withMVar open $ \live -> when live $
                      void (throwErrnoIfMinus1Retry "shutdown compiler lane" (shutdownLane fd 2))
              pure (ActiveLane interrupt (readMVar done))
          supervise lanes = readChan events >>= \event -> case event of
            ControlStopped result -> either throwIO pure result
            ReleaseFailed -> pure ()
            CancelLane command -> do
              let index = getU32LE (BS.reverse command)
              when (toInteger index >= toInteger (length lanes)) (fail "worker: unknown lane")
              let (lane,active) = lanes !! fromIntegral index
              current <- readIORef active
              interruptLane current
              settled <- joinLane current
              case settled of
                Just _ -> pure ()
                Nothing -> do
                  fresh <- throwErrnoIfMinus1Retry "accept compiler lane"
                    (acceptLane (fromIntegral listener) nullPtr nullPtr)
                  launch lane fresh >>= writeIORef active
                  BS.hPut control command
                  hFlush control
                  supervise lanes
      completed <- captureCompletion $ do
        lanes <- forM (zip [0..] fds) $ \(index,fd) -> do
          let lane = SharedLane index
          active <- launch lane (fromIntegral fd) >>= newIORef
          modifyIORef' acquired (active :)
          pure (lane,active)
        done <- newEmptyMVar
        let finish result = putMVar done () >> writeChan events (ControlStopped result)
        bracket (forkFinally (restore readCommands) finish)
          (\reader -> killThread reader >> readMVar done) $ \_ -> do
            -- A package proof precedes descriptor acquisition. Confirm the
            -- installed streams and the actual RTS grant only after launch.
            capabilities <- getNumCapabilities
            BS.hPut control ("TPLANE05" <> putU32LE (fromIntegral (length lanes))
              <> putU32LE (fromIntegral capabilities))
            hFlush control
            supervise lanes
      -- Include partial startup. Stop all lanes before joining any, then
      -- propagate every release failure before compiler-universe cleanup.
      active <- readIORef acquired >>= mapM readIORef
      let joined current = joinLane current >>= maybe (pure ()) throwIO
      failures <- attemptReleases
        [(ExecutorStop, operation) | operation <- map interruptLane active ++ map joined active]
      finishCompletion (appendCleanupFailures completed failures)
  where
    validFd :: Int -> Bool
    validFd fd = fd > 2 && fd <= fromIntegral (maxBound :: CInt)

-- Private typed diagnostics avoid per-request redirection of process handles.
-- Native demand shares the byte budget; check its final balance at settlement.
capturePrivate :: IO Integer -> IO (Completion WorkerResponse)
  -> IO (Completion WorkerResponse, CaptureOutcome)
capturePrivate remaining action = mask $ \restore -> do
  output <- newIORef (0, [])
  let write line = do
        (used,_) <- readIORef output
        when (used <= maxResponsePayloadBytes) $ do
          encoded <- evaluate (boundedUtf8 (maxResponsePayloadBytes - used) (line ++ "\n"))
          atomicModifyIORef' output $ \(count,rows) -> case encoded of
            Just row | count + byteLength row <= maxResponsePayloadBytes ->
              let !total = count + byteLength row in ((total,row:rows),())
            _ -> ((maxResponsePayloadBytes + 1,[]),())
  completed <- flattenCompletion <$> captureCompletion (restore (withCompilerDiagnostics write action))
  -- A lazy HMI may retain an old compiler hook. A closed diagnostic scope
  -- neither retains that request's bytes nor admits delayed observations.
  (size,rows) <- atomicModifyIORef' output $ \current -> ((maxResponsePayloadBytes + 1,[]),current)
  unless (null (completionFailures completed)) (void (finishCompletion completed))
  budget <- remaining
  let capture = if size <= budget
        then Captured BS.empty (BS.concat (reverse rows))
        else RejectedCapture (CaptureRejection CaptureDiagnosticsExceeded budget 0 size Nothing)
  pure (completed,capture)
