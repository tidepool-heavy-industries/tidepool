module SourceCoordinateDependent (Dependent(..), probe) where

import SourceCoordinateFamily (Payload(..))

data Dependent = Wrapped Payload | Empty deriving (Eq, Ord, Show)

probe :: Bool
probe = Wrapped Null == Empty
