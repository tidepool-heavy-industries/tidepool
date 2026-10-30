{-# LANGUAGE FlexibleContexts #-}
{-# LANGUAGE OverloadedStrings #-}

module AgentSpec (agentSpec) where

import Tidepool.Agent.Watch (Watches)
import Control.Monad.Freer (Member)
import Tidepool.Agent.Contract
import qualified Project.Tools as Tools
import Tidepool.Agent.Reply (Replies)
import Tidepool.Effects.Core (ActorContext, BoundWorktree, Commands, Jev, Console, Notifications, Reflect)
import qualified Project.Watchdog as Watchdog

-- Children do not have Journal in their effect row, so the project's
-- journal-backed nudge hook cannot be installed there. Keep the shared
-- watchdog baseline until the runtime can supply that effect.
agentSpec ::
  ( KnownToolEffects effects, ConcurrentEffects effects
  , Member Commands effects, Member Watches effects, Member Console effects, Member Jev effects
  , Member ActorContext effects, Member Notifications effects, Member Reflect effects
  , Member Replies effects, Member BoundWorktree effects
  ) =>
  AgentSpec (Tools.WorkspaceTools effects) effects
agentSpec = defaultSpec
  { specTools = Tools.tools
  , afterTool = Just (Watchdog.watchBy (const Watchdog.coreHeuristics))
  }
