module CanonicalPartialConsumer (usePartial) where

import qualified CanonicalPartial

{-# NOINLINE usePartial #-}
usePartial :: Int -> Int
usePartial value = relay (CanonicalPartial.partial (Just value))

-- A selected group without constructor observations can transfer to a sibling.
{-# NOINLINE relay #-}
relay :: Int -> Int
relay value = value
