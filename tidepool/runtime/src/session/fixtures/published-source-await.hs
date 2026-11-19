module PublishedAwait where

import qualified Tidepool.Agent.Ref.Internal as Ref
import qualified Tidepool.Agent.Reply.Internal as Reply
import qualified Tidepool.Agent.Watch as Watch

{-# NOINLINE waitFor #-}
waitFor :: Int -> Watch.Await Int
waitFor ident = Watch.result (Reply.Request (Reply.RequestId ident) (Ref.internalAgentRef 7 1))
