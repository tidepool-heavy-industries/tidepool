module CandidateOriginalParent where

import Data.List (reverse)
import OptionalAnchor (anchor)

{-# NOINLINE parent #-}
parent :: Int -> [Int]
parent value = packageFunction [value, anchor]

{-# NOINLINE packageFunction #-}
packageFunction :: [Int] -> [Int]
packageFunction = reverse
