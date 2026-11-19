{-# LANGUAGE TypeFamilies, NoPolyKinds, PatternSynonyms #-}
module Tidepool.Session.Lib.G1 (Box(..), Choice(..), answer, spareAnswer, pattern ValueBox) where
data Box = Box { unBox :: Int }
class Choice a where
  type Chosen a
  choose :: a -> Int
instance Choice Int where
  type Chosen Int = Bool
  choose _ = 42
type family Standalone a
type instance Standalone Char = Int
{-# NOINLINE answer #-}
answer :: Int
answer = choose (0 :: Int)
{-# NOINLINE spareAnswer #-}
spareAnswer :: Int -> Int
spareAnswer value = value + 75
pattern ValueBox :: Int -> Box
pattern ValueBox value <- Box value where
  ValueBox value = Box (spareAnswer value)
