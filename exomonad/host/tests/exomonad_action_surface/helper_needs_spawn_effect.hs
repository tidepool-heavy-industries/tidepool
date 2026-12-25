{-# LANGUAGE DataKinds #-}
{-# LANGUAGE OverloadedStrings #-}

module HelperNeedsSpawnEffect where

import Control.Monad.Freer (Eff)
import Data.Text (Text)
import Tidepool.Agent.Contract (AgentSpec, NoTools, defaultSpec)
import Tidepool.Actors.Exomonad

type MinimalSpec = AgentSpec NoTools '[]

minimalSpec :: MinimalSpec
minimalSpec = defaultSpec

fixtureModel :: Model DeepSeek
fixtureModel = deepSeek "fixture" "flash" (DeepSeekOptions DeepSeekLow)

-- A captured fork and a fresh call ask for different model effects.
spawnHelper :: Text -> Eff '[AgentLaunch, ForkAgent DeepSeek, Replies, Watches] (Either SpawnError AgentRef)
spawnHelper prompt = spawnSubagent (FreshCtx prompt) SameDir
  (defaultSpawnOptions fixtureModel minimalSpec)
