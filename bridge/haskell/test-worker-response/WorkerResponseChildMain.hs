module Main (main) where

import System.Environment (getArgs)
import WorkerResponseCases (SharedCase(..), partialBootChild, sharedChild, workerChild, compilerClusterChild)

main :: IO ()
main = getArgs >>= \arguments -> case arguments of
  ["--compiler-cluster", scratch] -> compilerClusterChild scratch
  ["--shared-partial"] -> partialBootChild
  ["--shared-begin"] -> sharedChild RearmBegin
  ["--shared"] -> sharedChild RearmLane
  ["--shared-source"] -> sharedChild RearmSource
  ["--shared-unsafe"] -> sharedChild FailRelease
  ["--worker", scratch] -> workerChild False scratch
  ["--worker-one-fd-slot", scratch] -> workerChild True scratch
  _ -> fail "worker-response child requires role and scratch directory"
