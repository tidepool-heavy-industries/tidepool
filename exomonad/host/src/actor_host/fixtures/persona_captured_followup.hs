followUp <- askHelper (fst saved) "Which planet is next?"
display (either id id (snd followUp))
