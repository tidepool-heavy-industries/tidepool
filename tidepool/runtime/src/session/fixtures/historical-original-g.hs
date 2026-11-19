module HistoricalOriginalG (g, alternate) where

import HistoricalOriginalH (h, alternateLeaf)

{-# NOINLINE g #-}
g :: Int
g = h

{-# NOINLINE alternate #-}
alternate :: Int
alternate = alternateLeaf
