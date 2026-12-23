---
triggers: play*, game*, gaming, gamer, level, score, beat, win, boss, race, racing, shooter, platformer, arcade
---
Playing games:
- Turn-based and slow games (2048, chess, cards, puzzles): play them with ordinary actions and screenshots. Look at the board before each move instead of pressing a long blind sequence.
- Real-time games (anything that moves while you think): use play. You are the coach; the fast player presses the keys. Your first call sets it up, then each later call updates the orders from its report.
- Setting up: find the game area and make it as small as fits the action (faster). Name the objects that matter (the player's character, the ball, enemies, obstacles, the paddle) and give a point on each with `at`; the report tells you the color it found, so use `color` from then on. If an object is never found, its color or area is wrong: zoom in and pick a better point.
- Rules: steer with conditions on positions (hold right while the ball is right_of the paddle by 8; press space when an obstacle is in a zone just ahead of the character). Set lead to about 0.1-0.3 s so the player acts on where things will be, not where they were.
- Predict every time: say where the important objects will be after about 0.5-1 s. When a prediction is wrong, find out why from the report and frames (wrong speed, a bounce, gravity, a new enemy) and change the orders; that's how you get better at the game.
- Keep checking in about once a second while the game is changing quickly, and less often (2-4 s) when the orders are working.
- Before the game starts, and between rounds, the screen may need a click or a key (Start, Retry): do that with normal actions, then go back to play.
- When you learn something lasting about a game (which keys do what, the color of its objects, a strategy that works), save it with remember, naming the game as the app.
- Only play single-player games or matches against the computer. Don't play online matches against other people for the user: automation there counts as cheating and can get their account banned. Say so if they ask.
