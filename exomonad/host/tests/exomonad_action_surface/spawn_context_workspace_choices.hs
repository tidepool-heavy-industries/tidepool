{-# LANGUAGE DataKinds #-}
{-# LANGUAGE OverloadedStrings #-}

module SpawnContextWorkspaceChoices where

import Control.Monad.Freer (Eff)
import Data.Text (Text)
import Tidepool.Agent.Contract (AgentSpec, NoTools, defaultSpec)
import Tidepool.Actors.Exomonad

type MinimalSpec = AgentSpec NoTools '[]

minimalSpec :: MinimalSpec
minimalSpec = defaultSpec

fixtureModel :: Model DeepSeek
fixtureModel = deepSeek "fixture" "flash" (DeepSeekOptions DeepSeekLow)

freshFork :: Text -> Eff '[AgentLaunch, SpawnAgent DeepSeek] (Either SpawnError AgentRef)
freshFork prompt = spawnSubagent (FreshCtx prompt) (ForkWorktree projectHead)
  (defaultSpawnOptions fixtureModel minimalSpec)

forkFromCheckpoint
  :: ContextCheckpoint DeepSeek
  -> Workspace
  -> Eff '[AgentLaunch, ForkAgent DeepSeek] (Either SpawnError AgentRef)
forkFromCheckpoint captured workspace =
  spawnSubagent (ForkCtx captured) workspace (defaultSpawnOptions fixtureModel minimalSpec)

sharedDirectory :: Eff '[AgentLaunch, SpawnAgent DeepSeek] (Either SpawnError AgentRef)
sharedDirectory = spawnSubagent (FreshCtx "inspect current files") SameDir
  (defaultSpawnOptions fixtureModel minimalSpec)

retainedWorkspace
  :: WorkspaceHandle
  -> Eff '[AgentLaunch, SpawnAgent DeepSeek] (Either SpawnError AgentRef)
retainedWorkspace handle = spawnSubagent (FreshCtx "continue in this workspace")
  (ExistingWorkspace handle) (defaultSpawnOptions fixtureModel minimalSpec)
