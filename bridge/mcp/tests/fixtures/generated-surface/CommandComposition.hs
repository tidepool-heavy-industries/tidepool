{-# LANGUAGE FlexibleContexts #-}
module CommandComposition where

import Control.Monad.Freer (Eff, Member)
import Data.Text (Text)
import qualified Tidepool.Command as Cmd
import Tidepool.Command (Commands)
import Tidepool.Agent.Watch (Watches)

example :: forall effs. (Member Commands effs, Member Watches effs) => Eff effs (Maybe Text, Either Cmd.OutputIssue Text)
example = do
  result <- Cmd.run (Cmd.withMemory (Cmd.MiB 256) (Cmd.argv ["printf", "hello\n"]))
  pure (Cmd.failure result, Cmd.stdout result)
