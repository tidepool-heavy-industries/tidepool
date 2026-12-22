module Main (main, tests) where

import Control.Exception (bracket)
import System.Directory (createDirectory, getTemporaryDirectory, removeFile, removeDirectoryRecursive)
import System.IO (openTempFile, hClose)
import Tidepool.Test.Runner (TestTree, runTests, testCase, testGroup)
import WorkerResponseCases
  ( checkPartialLaneBoot, checkSharedChannels, SharedCase(..), check, checkResponseProgress, checkTransactionGcDiagnostic, checkCaptureSamples, checkSourceBorrowing, checkSourceBorrowCancellation, checkSourceRefusal, checkRefusalTerminal, checkNativeExchangeFailures, checkPartialAcquisition, checkSourceFreeCleanup, checkCompilerClusterReuse
  , checkCompilerClusterCleanup, checkCompilerClusterCancellation )

main :: IO ()
main = runTests tests

tests :: TestTree
tests = testGroup "worker-response"
  [ testCase "response bounds async unwind and next request" (withScratch check)
  , testCase "shared lanes refuse partial startup before acknowledgement" checkPartialLaneBoot
  , testCase "shared lanes preserve admission after cancelled partial BEGIN" (checkSharedChannels RearmBegin)
  , testCase "shared lanes isolate diagnostic streams and join cancellation" (checkSharedChannels RearmLane)
  , testCase "shared lanes unblock a draining SOURCE borrower on cancellation" (checkSharedChannels RearmSource)
  , testCase "shared lanes join blocked siblings on release failure" (checkSharedChannels FailRelease)
  , testCase "response progress precedes draining the pipe and is opt-in" (withScratch checkResponseProgress)
  , testCase "transaction GC diagnostic is opt-in at orderly END" (withScratch checkTransactionGcDiagnostic)
  , testCase "capture refusal retains bounded raw stderr evidence and exhausted budgets" (withScratch checkCaptureSamples)
  , testCase "SOURCE borrow serializes tasks and rejects foreign thread stale request stage and native queries" (withScratch checkSourceBorrowing)
  , testCase "SOURCE refusal is shared only after authorization and preserves END and fresh requests" (withScratch checkSourceRefusal)
  , testCase "native refusal admits final failures and rejects swallowed success and diagnostics" (withScratch checkRefusalTerminal)
  , testCase "SOURCE borrow cancellation and partial replies poison without deadlock" (withScratch checkSourceBorrowCancellation)
  , testCase "native exchange rejects stale and oversized framing" (withScratch checkNativeExchangeFailures)
  , testCase "source-free cleanup failure suppresses Ready" (withScratch checkSourceFreeCleanup)
  , testCase "partial FD acquisition unwinds and recovers" (withScratch checkPartialAcquisition)
  , testCase "real compiler refusal preserves worker reuse" (withScratch checkCompilerClusterReuse)
  , testCase "real compiler body survives unsafe capture and retires" (withScratch checkCompilerClusterCleanup)
  , testCase "real compiler cancellation retires without terminal report" (withScratch checkCompilerClusterCancellation)
  ]

withScratch :: (FilePath -> IO a) -> IO a
withScratch action = bracket temporary removeDirectoryRecursive action
  where
    temporary = do
      root <- getTemporaryDirectory
      (path, handle) <- openTempFile root "tidepool-response-test"
      hClose handle
      removeFile path
      createDirectory path
      pure path
