{-# LANGUAGE DataKinds #-}
{-# LANGUAGE DeriveAnyClass #-}
{-# LANGUAGE DeriveGeneric #-}
{-# LANGUAGE FlexibleContexts #-}
{-# LANGUAGE OverloadedStrings #-}
{-# LANGUAGE TypeApplications #-}
{-# LANGUAGE TypeOperators #-}
module AgentSpec (agentSpec) where

import Tidepool.Agent.Watch (Watches)
import Control.Monad.Freer (Eff, Member)
import Data.Text (Text)
import GHC.Generics (Generic)
import Tidepool.Aeson.FromJSON (FromJSON)
import Tidepool.Agent.Contract
import Tidepool.Actors.Exomonad hiding (Call, (:-))
import qualified Tidepool.Agent.Contract as A
import qualified Tidepool.Command as Cmd
import qualified Exomonad.Models as Models

data LifetimeProbe = LifetimeProbe { topic :: Text }
  deriving (Generic, FromJSON, JsonSchema)

data LifetimeTools effects mode = LifetimeTools
  { lifetimeProbe :: mode :- Call LifetimeProbe Text
  , notebook :: HaskellTools effects mode
  }
  deriving Generic

agentSpec :: (KnownToolEffects effects, ConcurrentEffects effects, Member AgentLaunch effects, Member (SpawnAgent Models.PrimaryModelFamily) effects, Member Cmd.Commands effects, Member Watches effects)
          => AgentSpec (LifetimeTools effects) effects
agentSpec = defaultSpec
  { specTools = LifetimeTools
      { lifetimeProbe = presentWith id $ tool "Exercise the invocation lifetime boundary." (\_ -> pure "original-result")
      , notebook = haskellTools
      }
  , afterTool = Just (afterProbe Models.primaryModel)
  }

afterProbe :: (KnownFamily modelFamily, Member AgentLaunch effects, Member (SpawnAgent modelFamily) effects, Member Cmd.Commands effects, Member Watches effects)
           => Model modelFamily -> ToolCall -> ToolResult -> Eff effects Annotation
afterProbe model call _
  | toolCallName call /= "lifetime_probe" = pure NoAnnotation
  | otherwise = do
      _ <- spawnSubagent (FreshCtx "invocation deadline child") SameDir
        ((defaultSpawnOptions model (A.defaultWorkbenchSpec @'[Replies]))
          { spawnLabel = Just "invocation-deadline-child", spawnLifetime = InvocationOwned })
      _ <- Cmd.quiet (Cmd.run (Cmd.argv ["printf", "unreachable-slot-result"]))
      pure (Annotated "slot-finished")
