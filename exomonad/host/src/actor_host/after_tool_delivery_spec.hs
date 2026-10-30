{-# LANGUAGE FlexibleContexts #-}
{-# LANGUAGE OverloadedStrings #-}
module AgentSpec (agentSpec) where

import Tidepool.Agent.Watch (Watches)
import Control.Monad.Freer (Member)
import Tidepool.Agent.Contract
import qualified Tidepool.Command as Cmd
import qualified Project.Tools as Tools

agentSpec :: (KnownToolEffects effects, ConcurrentEffects effects, Member Cmd.Commands effects, Member Watches effects)
          => AgentSpec (Tools.SpecTools effects) effects
agentSpec = defaultSpec
  { specTools = Tools.tools
  , afterTool = Just afterDelivery
  }
  where
    afterDelivery call _
      | toolCallName call == "probe" || toolCallName call == "haskell" = do
          _ <- Cmd.quiet (Cmd.run (Cmd.argv
            [ "sh", "-c"
            , "printf x >> after-tool-entries; printf ready > after-tool-ready; while ! test -f after-tool-release; do sleep 0.05; done"
            ]))
          pure (Annotated "presentation-finished")
      | otherwise = pure NoAnnotation
