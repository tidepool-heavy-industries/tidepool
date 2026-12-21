module CanonicalPartialConsumer (usePartial, independent) where

import qualified CanonicalPartial

{-# NOINLINE usePartial #-}
usePartial :: Int -> Int
usePartial value = relay (CanonicalPartial.partial (Just value))

-- A selected group without constructor observations can transfer to a sibling.
{-# NOINLINE relay #-}
relay :: Int -> Int
relay value = value

-- A sibling can offer this group even when only usePartial is reached.
{-# NOINLINE independent #-}
independent :: Int -> Int -> Int
independent _ value = value
