{-# LANGUAGE FlexibleContexts, NoMonomorphismRestriction #-}
module AgentSpec (agentSpec) where
import qualified Persona.Spec as Persona
import PublicStartupDependencyMissing ()
agentSpec = Persona.runtimeSpec
