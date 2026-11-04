{-# LANGUAGE GADTs, TypeFamilies, FlexibleInstances #-}
import qualified RetainedFamily
data Box where
  Box :: Int -> Box
type family Payload a
type instance Payload Bool = Int
class Tagged a where
  tag :: a -> Int
  tag _ = 0
instance Tagged Box where
  tag (Box value) = value
newtype Wrapped = Wrapped Int
pattern Unbox value = Box value
let value = Box 42
tag value
