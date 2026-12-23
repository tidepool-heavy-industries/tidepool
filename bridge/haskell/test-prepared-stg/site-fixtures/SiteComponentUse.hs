{-# LANGUAGE TypeApplications #-}
module SiteComponentUse (keepA, keepB, localAnswer) where
import SiteComponentFixture
import Tidepool.Actor (receive)
keepA = answerA
keepB = answerB

-- A private binder with the same occurrence and verb in a different owner.
{-# OPAQUE localAnswer #-}
localAnswer :: Maybe Int
localAnswer = hiddenReceive 1

{-# NOINLINE hiddenReceive #-}
hiddenReceive :: Int -> Maybe Int
hiddenReceive n = if n == 1 then receive @Int "private" else receive @Int "other"
