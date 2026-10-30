{-# LANGUAGE FlexibleContexts #-}
{-# LANGUAGE OverloadedStrings #-}

module AgentSpec (agentSpec) where

import Tidepool.Agent.Watch (Watches)
import Control.Monad.Freer (Member)
import Tidepool.Agent.Contract
import qualified Project.Tools as Tools
import qualified Project.Shell as Shell
import Tidepool.Effects.Core (BoundWorktree, Commands, Console, Jev, Reflect)
import Tidepool.Agent.Reply (Replies)

agentSpec ::
  ( KnownToolEffects effects, ConcurrentEffects effects
  , Member Commands effects, Member Watches effects, Member Console effects, Member Jev effects
  , Member Reflect effects
  , Member Replies effects, Member BoundWorktree effects
  ) =>
  AgentSpec (Tools.WorkspaceTools effects) effects
agentSpec = defaultSpec
  { specTools = Tools.tools
  , afterTool = Just Shell.afterTool
  }
