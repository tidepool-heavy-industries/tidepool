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
import Control.Monad.Freer (Eff, Member)
import Data.Kind (Type)
import Data.Proxy (Proxy (..))
import qualified Project.Tools as Tools
import Tidepool.Agent.Contract
import Tidepool.Agent.Reply (Replies)
import Tidepool.Agent.Watch (Watches)
import Tidepool.Effects.Core (BoundWorktree, Commands, Console, Jev, Journal, Reflect)
import qualified TurnEvents

-- The shared workspace also instantiates this spec for a read-only reviewer
-- whose row omits Journal. Leave that profile alone.
type family Journals (effects :: [Type -> Type]) :: Bool where
  Journals '[] = 'False
  Journals (Journal ': rest) = 'True
  Journals (other ': rest) = Journals rest

class Events (enabled :: Bool) effects where
  hook :: Proxy enabled -> Maybe (CompletedTurn -> Eff effects ())

instance Events 'False effects where
  hook _ = Nothing

instance (Member Jev effects, Member Journal effects, Member Reflect effects,
          Member Commands effects, Member Watches effects) => Events 'True effects where
  hook _ = Just TurnEvents.annotate

agentSpec :: forall effects.
  ( KnownToolEffects effects, ConcurrentEffects effects
  , Member Commands effects, Member Watches effects, Member Console effects
  , Member Jev effects, Member Reflect effects, Events (Journals effects) effects
  , Member Replies effects, Member BoundWorktree effects
  ) =>
  AgentSpec (Tools.WorkspaceTools effects) effects
agentSpec = BaseSpec.agentSpec { afterTurn = hook (Proxy :: Proxy (Journals effects)) }
