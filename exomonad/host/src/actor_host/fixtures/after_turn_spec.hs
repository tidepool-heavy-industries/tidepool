{-# LANGUAGE FlexibleContexts, OverloadedStrings #-}
module AgentSpec (agentSpec) where

import AfterTurn (remind)
import Control.Monad.Freer (Eff, Member, send)
import Tidepool.Agent.Contract
import Tidepool.Effects.Core (Jev (JevAskWith), Notifications, TurnItem (..))

agentSpec :: (KnownToolEffects effects, ConcurrentEffects effects,
              Member Jev effects, Member Notifications effects)
          => AgentSpec (WorkbenchTools effects) effects
agentSpec = defaultWorkbenchSpec { afterTurn = Just observe }

observe :: (Member Jev effects, Member Notifications effects)
        => CompletedTurn -> Eff effects ()
observe turn = case turnDisposition turn of
  Finishing -> remind turn
  Continuing
    | calls == ["broken"] -> error "deliberate after-turn failure"
    | calls == ["left", "right"] && results == calls -> do
        _ <- send (JevAskWith (completedTurnId turn))
        pure ()
    | otherwise -> pure ()
  where
    calls = [key | TurnToolCall key name _ <- completedItems turn, name == "haskell_sync"]
    results = [key | TurnToolResult key output <- completedItems turn, output /= ""]
