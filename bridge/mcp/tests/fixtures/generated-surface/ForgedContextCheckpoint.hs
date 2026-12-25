{-# LANGUAGE OverloadedStrings #-}
module ForgedContextCheckpoint where
import qualified Tidepool.Actors.Spawn as Spawn
forged :: Spawn.ContextCheckpoint modelFamily
forged = Spawn.ContextCheckpoint "arbitrary-token"
