{-# LANGUAGE DataKinds, DeriveGeneric, FlexibleContexts, OverloadedStrings, TypeOperators #-}
module AgentSpec (agentSpec) where
import GHC.Generics (Generic)
import Tidepool.Agent.Contract hiding (haskell)
import Persona.Spec (PersonaEffects)
data TerminalTools mode = TerminalTools
  { haskell :: mode :- Sync (HaskellCell PersonaEffects) } deriving (Generic)
agentSpec :: Subset PersonaEffects (ContextOrderedEffects effects) => AgentSpec TerminalTools effects
agentSpec = defaultSpec
  { specTools = TerminalTools { haskell = haskellTool "Run the terminal reply notebook." } }
