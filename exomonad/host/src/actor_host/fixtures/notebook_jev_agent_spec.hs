{-# LANGUAGE FlexibleContexts #-}

module AgentSpec (agentSpec) where

import Tidepool.Agent.Contract

agentSpec ::
  ( KnownToolEffects effects
  , ConcurrentEffects effects
  ) =>
  AgentSpec (WorkbenchTools effects) effects
agentSpec = defaultWorkbenchSpec
