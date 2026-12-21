module BoundPreparedA where

{-# NOINLINE __result #-}
__result :: [Int] -> [Int]
__result values = helper values

{-# NOINLINE helper #-}
helper :: [Int] -> [Int]
helper = reverse

{-# NOINLINE alternate #-}
alternate :: [Int] -> [Int]
alternate values = other values

{-# NOINLINE other #-}
other :: [Int] -> [Int]
other = map id
