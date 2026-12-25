{-# LANGUAGE DataKinds #-}
{-# LANGUAGE OverloadedStrings #-}

module MinimalSpawn where

import Control.Monad.Freer (Eff)
import Tidepool.Agent.Contract (AgentSpec, NoTools, defaultSpec)
import Tidepool.Actors.Exomonad
import Tidepool.Effects.Authored (Console)

type MinimalSpec = AgentSpec NoTools '[Console]

minimalSpec :: MinimalSpec
minimalSpec = defaultSpec

fixtureModel :: Model DeepSeek
fixtureModel = deepSeek "fixture" "flash" (DeepSeekOptions DeepSeekLow)

spawnMinimal :: Eff '[AgentLaunch, SpawnAgent DeepSeek] (Either SpawnError AgentRef)
spawnMinimal = spawnSubagent (FreshCtx "inspect the repository") SameDir
  (defaultSpawnOptions fixtureModel minimalSpec)
