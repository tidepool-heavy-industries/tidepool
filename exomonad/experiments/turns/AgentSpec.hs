{-# LANGUAGE UndecidableInstances #-}
{-# LANGUAGE DataKinds #-}
{-# LANGUAGE FlexibleContexts #-}
{-# LANGUAGE FlexibleInstances #-}
{-# LANGUAGE KindSignatures #-}
{-# LANGUAGE MultiParamTypeClasses #-}
{-# LANGUAGE ScopedTypeVariables #-}
{-# LANGUAGE TypeFamilies #-}
{-# LANGUAGE TypeOperators #-}

module AgentSpec (agentSpec) where

import qualified BaseSpec
import qualified Cartridges.Advice as Advice
import Control.Monad.Freer (Member)
import Data.Kind (Type)
import Data.Proxy (Proxy (..))
import qualified Project.Tools as Tools
import Tidepool.Agent.Contract
import Tidepool.Agent.Reply (Replies)
import Tidepool.Agent.Watch (Watches)
import Tidepool.Effects.Core (ActorContext, BoundWorktree, Commands, Console, Jev, Journal, Notifications, Reflect)
import qualified TurnEvents

-- The shared workspace also instantiates this spec for a read-only reviewer
-- whose row omits Journal. Leave that profile alone.
type family Journals (effects :: [Type -> Type]) :: Bool where
  Journals '[] = 'False
  Journals (Journal ': rest) = 'True
  Journals (other ': rest) = Journals rest

class Events (enabled :: Bool) effects where
  install :: Proxy enabled -> AgentSpec tools effects -> AgentSpec tools effects

instance Events 'False effects where
  install _ = id

instance (Member ActorContext effects, Member Notifications effects,
          Member Jev effects, Member Journal effects, Member Reflect effects,
          Member Commands effects, Member Watches effects) => Events 'True effects where
  install _ spec = spec
    { afterTurn = Just TurnEvents.annotate
    , afterTool = Just (Advice.after (afterTool spec))
    }

agentSpec :: forall effects.
  ( KnownToolEffects effects, ConcurrentEffects effects
  , Member Commands effects, Member Watches effects, Member Console effects
  , Member Jev effects, Member Reflect effects, Events (Journals effects) effects
  , Member Replies effects, Member BoundWorktree effects
  ) =>
  AgentSpec (Tools.WorkspaceTools effects) effects
agentSpec = install (Proxy :: Proxy (Journals effects)) BaseSpec.agentSpec
