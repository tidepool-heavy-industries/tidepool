module SourceCoordinateFamily (Payload(..), dependent) where

data Payload
  = Object [(String, Payload)]
  | Array [Payload]
  | String String
  | Number Int
  | Bool Bool
  | Null
  deriving (Eq, Ord, Show)

dependent :: Payload -> Bool
dependent value = value == Null
