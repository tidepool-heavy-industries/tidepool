module Persona.Trial where
import Prelude
data Seed = Seed Int Int Int deriving Show
data LeafJob = LeafJob Int Int deriving Show
data LeafResult = LeafResult Int Int deriving Show
data Relay = Relay Int Int deriving Show

job :: Seed -> LeafJob
job (Seed a b c) = LeafJob (a+b) (b*c)
evaluateJob :: LeafJob -> LeafResult
evaluateJob (LeafJob x y) = LeafResult (x*y) (y-x)
relay :: Seed -> LeafResult -> Relay
relay (Seed a _ c) (LeafResult p d) = Relay (p+a) (d*c)
consume :: Relay -> Int
consume (Relay p d) = p*3+d
