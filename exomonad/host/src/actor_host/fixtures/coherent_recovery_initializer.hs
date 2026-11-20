{-# LANGUAGE FlexibleContexts #-}
{-# LANGUAGE NoMonomorphismRestriction #-}
{-# LANGUAGE OverloadedStrings #-}
module AgentSpec (agentSpec) where

import Tidepool.Agent.Contract (AgentSpec (..))
import qualified Tidepool.Effects.Authored as Files
import qualified Persona.Spec as Persona

agentSpec = let original = Persona.agentSpec in original
  { initialContext = Just $ \input -> do
      before <- Files.readFile "initializer-count.txt" >>= either (error . show) pure
      Files.writeFile "initializer-count.txt" (before <> "x") >>= either (error . show) pure
      case initialContext original of
        Just startup -> startup input
        Nothing -> error "Persona startup initializer missing"
  }
