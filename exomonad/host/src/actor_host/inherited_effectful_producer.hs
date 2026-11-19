{-# LANGUAGE DataKinds #-}
{-# LANGUAGE TypeApplications #-}

import qualified Tidepool.Agent.Contract as A
import Tidepool.Effects.Core (Commands)
import Tidepool.Actors.Exomonad

Right workerAgent <- spawnSubagent (FreshCtx "Return an effectful command closure.")
  (ForkWorktree currentCheckout)
  ((defaultSpawnOptions currentModel (A.defaultWorkbenchSpec @'[Replies, Commands, BoundWorktree]))
    { spawnLabel = Just "producer", spawnLifetime = ActorOwned })
Right worker <- request @(Text, Text -> Eff '[Replies, Watches, Commands, BoundWorktree] Cmd.Job) workerAgent ("producer capture" :: Text)
  (defaultRequestOptions { requestLabel = Just "producer" })
