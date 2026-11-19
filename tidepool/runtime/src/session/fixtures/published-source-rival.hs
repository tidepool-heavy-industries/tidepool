module PublishedRival where

import PublishedAwait (waitFor)
import qualified Tidepool.Agent.Watch as Watch

{-# NOINLINE rival #-}
rival :: Int -> Watch.Await Int
rival number = waitFor (number + 1)
