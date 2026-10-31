{-# LANGUAGE DataKinds, DeriveGeneric, FlexibleContexts, OverloadedStrings, TypeOperators #-}
module AgentSpec (agentSpec) where
import GHC.Generics (Generic)
import Tidepool.Agent.Contract hiding (haskell)
data TerminalTools effects mode = TerminalTools
  { haskell :: mode :- Sync (HaskellCell effects) } deriving (Generic)
agentSpec :: (KnownToolEffects effects, ConcurrentEffects effects, Subset effects (ContextOrderedEffects effects))
  => AgentSpec (TerminalTools effects) effects
agentSpec = defaultSpec
  { specTools = TerminalTools { haskell = haskellTool "Run the terminal reply notebook." } }
