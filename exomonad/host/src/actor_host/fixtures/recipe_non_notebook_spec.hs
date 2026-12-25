{-# LANGUAGE DeriveGeneric, FlexibleContexts, OverloadedStrings, TypeOperators #-}
module AgentSpec (agentSpec) where

import Data.Text (Text)
import GHC.Generics (Generic)
import Tidepool.Agent.Contract hiding (haskell)

data Echo mode = Echo { haskell :: mode :- RawCall Text } deriving Generic

agentSpec :: (KnownToolEffects effects, ConcurrentEffects effects) => AgentSpec Echo effects
agentSpec = defaultSpec
  { specTools = Echo { haskell = presentWith id (rawTool "Echo literal input" pure) }
  }
