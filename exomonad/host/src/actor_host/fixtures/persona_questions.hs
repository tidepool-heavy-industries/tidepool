{-# LANGUAGE FlexibleContexts, TypeApplications #-}
module Persona.Questions (askHelper) where

import Control.Monad.Freer (Eff, Member)
import Data.Text (Text)
import qualified Data.Text as Text
import Tidepool.Actors.Exomonad
import Tidepool.Agent.Reply (Replies)
import Tidepool.Agent.Watch (Watches)

{-# OPAQUE askHelper #-}
askHelper :: (Member Replies effects, Member Watches effects)
          => AgentRef -> Text -> Eff effects (AgentRef, Either Text Text)
askHelper worker question = do
  pending <- requestWithReplyTool @Text worker question defaultRequestOptions
  answer <- case pending of
    Left failure -> pure (Left (Text.pack (show failure)))
    Right handle -> either (Left . Text.pack . show) Right <$> await (result handle)
  pure (worker, answer)
