{-# LANGUAGE DataKinds #-}
{-# LANGUAGE OverloadedStrings #-}

module CannotSpawnWithoutAgentLaunch where

import Control.Monad.Freer (Eff)
import Tidepool.Agent.Contract (AgentSpec, NoTools, defaultSpec)
import Tidepool.Actors.Exomonad

type MinimalSpec = AgentSpec NoTools '[]

minimalSpec :: MinimalSpec
minimalSpec = defaultSpec

fixtureModel :: Model DeepSeek
fixtureModel = deepSeek "fixture" "flash" (DeepSeekOptions DeepSeekLow)

-- The empty child capability row does not grant the caller spawn authority.
branchOnSpawnAuthority :: Eff '[SpawnAgent DeepSeek, Replies, Watches] (Either SpawnError AgentRef)
branchOnSpawnAuthority = spawnSubagent (FreshCtx "inspect") SameDir
  (defaultSpawnOptions fixtureModel minimalSpec)
