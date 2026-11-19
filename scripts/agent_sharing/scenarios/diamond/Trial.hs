module Persona.Trial where
import Prelude

data BranchInput = LeftShard Int Int Int | RightShard Int Int Int deriving (Eq, Show)
data BranchResult = LeftEvidence Int Int | RightEvidence Int Int deriving (Eq, Show)
data MergeInput = MergeInput BranchResult BranchResult deriving (Eq, Show)
data MergeResult = Merged Int Int Int | RejectedPair deriving (Eq, Show)

analyse :: BranchInput -> BranchResult
analyse (LeftShard a b c) = LeftEvidence (a+b+c) (a+2*b+3*c)
analyse (RightShard a b c) = RightEvidence (a+b+c) (a+2*b+3*c)

merge :: MergeInput -> MergeResult
merge (MergeInput (LeftEvidence a l) (RightEvidence b r)) = Merged l r (100*l+r+a*b)
merge _ = RejectedPair

finalValue :: MergeResult -> Int
finalValue (Merged l r total) = 7*total+l-r
finalValue RejectedPair = -1
